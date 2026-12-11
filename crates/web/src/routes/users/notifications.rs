//! `NotificationPreferencesController` (`app/controllers/notification_preferences_controller.rb`):
//! - `index` (by id / by type+address)
//! - `category_index`
//! - `show` (by id / by type+address)
//! - `update` (by id / by type+address)
//! - `update_preferences_by_category`
//! - `update_all` (by id / by type+address)

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::users_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::UserId;
use serde_json::{Map, Value, json};

use super::{Outcome, Perm, parse_local_id, parse_user_param, require_user, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

const VALID_FREQS: &[&str] = &["immediately", "daily", "weekly", "never"];

enum CcLookup {
    ById(String),
    ByAddress(String, String),
}

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn index_by_id(
    State(app): State<AppState>,
    Path((user_id, cc_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| index_action(call, user_id, CcLookup::ById(cc_id))).await
}

pub async fn index_by_address(
    State(app): State<AppState>,
    Path((user_id, cc_type, address)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        index_action(call, user_id, CcLookup::ByAddress(cc_type, address))
    })
    .await
}

pub async fn category_index_by_id(
    State(app): State<AppState>,
    Path((user_id, cc_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        category_index_action(call, user_id, CcLookup::ById(cc_id))
    })
    .await
}

pub async fn show_by_id(
    State(app): State<AppState>,
    Path((user_id, cc_id, notification)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        show_action(call, user_id, CcLookup::ById(cc_id), notification)
    })
    .await
}

pub async fn show_by_address(
    State(app): State<AppState>,
    Path((user_id, cc_type, address, notification)): Path<(String, String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        show_action(call, user_id, CcLookup::ByAddress(cc_type, address), notification)
    })
    .await
}

pub async fn index_self_by_id(
    State(app): State<AppState>,
    Path(cc_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| index_action(call, "self".into(), CcLookup::ById(cc_id))).await
}

pub async fn index_self_by_address(
    State(app): State<AppState>,
    Path((cc_type, address)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        index_action(call, "self".into(), CcLookup::ByAddress(cc_type, address))
    })
    .await
}

pub async fn show_self_by_id(
    State(app): State<AppState>,
    Path((cc_id, notification)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        show_action(call, "self".into(), CcLookup::ById(cc_id), notification)
    })
    .await
}

pub async fn show_self_by_address(
    State(app): State<AppState>,
    Path((cc_type, address, notification)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        show_action(call, "self".into(), CcLookup::ByAddress(cc_type, address), notification)
    })
    .await
}

pub async fn update_by_id(
    State(app): State<AppState>,
    Path((cc_id, notification)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        update_action(call, CcLookup::ById(cc_id), notification)
    })
    .await
}

pub async fn update_by_address(
    State(app): State<AppState>,
    Path((cc_type, address, notification)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        update_action(call, CcLookup::ByAddress(cc_type, address), notification)
    })
    .await
}

pub async fn update_by_category_id(
    State(app): State<AppState>,
    Path((cc_id, category)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        update_category_action(call, CcLookup::ById(cc_id), category)
    })
    .await
}

pub async fn update_all_by_id(
    State(app): State<AppState>,
    Path(cc_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| update_all_action(call, CcLookup::ById(cc_id))).await
}

pub async fn update_all_by_address(
    State(app): State<AppState>,
    Path((cc_type, address)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| {
        update_all_action(call, CcLookup::ByAddress(cc_type, address))
    })
    .await
}

// ============================================================================
// Helpers
// ============================================================================

/// Ruby `String#underscore.gsub(/\s/, "_")` for Canvas notification names/categories.
fn rails_slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    for i in 0..chars.len() {
        let c = chars[i];
        if c.is_whitespace() || c == '-' {
            out.push('_');
        } else if c.is_ascii_uppercase() {
            if i > 0 {
                let prev = chars[i - 1];
                let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
                if prev.is_ascii_lowercase() || prev.is_ascii_digit() || (prev.is_ascii_uppercase() && next_lower) {
                    out.push('_');
                }
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Ruby `String#titleize` for notification names / category slugs.
fn rails_titleize(s: &str) -> String {
    rails_slug(s)
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut cs = w.chars();
            match cs.next() {
                None => String::new(),
                Some(first) => first.to_ascii_uppercase().to_string() + cs.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_category(category_name: &str) -> String {
    match category_name {
        "discussionentry" => "DiscussionEntry".into(),
        "discussion_mention" => "DiscussionMention".into(),
        "reported_reply" => "ReportedReply".into(),
        other => rails_titleize(other),
    }
}

fn default_frequency_for_category(category: Option<&str>) -> &'static str {
    match category.unwrap_or("") {
        "All Submissions"
        | "Announcement Created By You"
        | "Announcement Reply"
        | "Calendar"
        | "Course Content"
        | "Conversation Created"
        | "Discussion"
        | "Files"
        | "Student Appointment Signups"
        | "TestNever" => "never",
        "Account Notification"
        | "Added To Conversation"
        | "Announcement"
        | "Appointment Availability"
        | "Appointment Signups"
        | "Appointment Cancelations"
        | "Conversation Message"
        | "Grading"
        | "Invitation"
        | "DiscussionMention"
        | "Migration"
        | "Recording Ready"
        | "Registration"
        | "ReportedReply"
        | "TestImmediately" => "immediately",
        "Due Date" | "Grading Policies" | "TestWeekly" => "weekly",
        _ => "daily",
    }
}

fn policy_json(frequency: &str, notif: &db::NotificationRow) -> Value {
    let mut m = Map::new();
    m.insert("frequency".into(), Value::String(frequency.to_string()));
    m.insert("notification".into(), Value::String(rails_slug(&notif.name)));
    m.insert(
        "category".into(),
        notif
            .category
            .as_deref()
            .map(|c| Value::String(rails_slug(c)))
            .unwrap_or(Value::Null),
    );
    Value::Object(m)
}

async fn load_cc(
    call: &Call,
    me: i64,
    user_id_raw: &str,
    lookup: &CcLookup,
) -> Result<Result<(i64, db::CommChannelRow), Response>, Fallback> {
    let target_id = parse_user_param(user_id_raw, me)?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Ok(Err(call.error(ApiError::NotFound)));
    }
    let cc = match lookup {
        CcLookup::ById(raw) => {
            let cc_id = parse_local_id(raw)?;
            db::find_unretired_cc_by_id(pool, target_id, cc_id).await?
        }
        CcLookup::ByAddress(cc_type, address) => {
            db::find_unretired_cc_by_address(pool, target_id, cc_type, address).await?
        }
    };
    let Some(cc) = cc else {
        return Ok(Err(call.error(ApiError::NotFound)));
    };
    if target_id != me {
        let scope = GroupScope {
            users: vec![UserId(me), UserId(target_id)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(call, &scope).await?;
        let allowed = perm
            .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "view_statistics"))
            .await?;
        if !allowed {
            return Ok(Err(unauthorized(call)));
        }
    }
    Ok(Ok((target_id, cc)))
}

async fn ensure_all_policies(
    call: &Call,
    cc: &db::CommChannelRow,
) -> Result<Vec<(db::NotificationPolicyRow, db::NotificationRow)>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let notifications = db::list_all_notifications(pool).await?;
    let mut existing = db::list_notification_policies(pool, cc.id).await?;
    let notif_by_id: HashMap<i64, &db::NotificationRow> =
        notifications.iter().map(|n| (n.id, n)).collect();
    let mut existing_ids: HashSet<i64> = existing.iter().filter_map(|p| p.notification_id).collect();
    let now = call.ctx.clock.now_naive();

    for n in &notifications {
        if !existing_ids.contains(&n.id) {
            let freq = default_frequency_for_category(n.category.as_deref());
            let row = db::insert_notification_policy_if_missing(pool, cc.id, n.id, freq, now).await?;
            existing_ids.insert(n.id);
            existing.push(row);
        }
    }

    let mut out = Vec::new();
    for p in existing {
        if let Some(nid) = p.notification_id {
            if let Some(&n) = notif_by_id.get(&nid) {
                out.push((p, n.clone()));
            }
        }
    }
    Ok(out)
}

async fn find_notification_by_param(
    pool: &canvas_db::PgPool,
    raw_name: &str,
) -> Result<Option<db::NotificationRow>, canvas_db::Error> {
    let target_name = if raw_name == "Confirm SMS Communication Channel" {
        raw_name.to_string()
    } else {
        rails_titleize(raw_name)
    };
    let all = db::list_all_notifications(pool).await?;
    Ok(all.into_iter().find(|n| n.name == target_name))
}

// ============================================================================
// Actions
// ============================================================================

async fn index_action(call: Call, user_id_raw: String, lookup: CcLookup) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (_uid, cc) = match load_cc(&call, me, &user_id_raw, &lookup).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let policies = ensure_all_policies(&call, &cc).await?;
    let list: Vec<Value> = policies
        .iter()
        .map(|(p, n)| policy_json(&p.frequency, n))
        .collect();
    Ok(call.json(json!({ "notification_preferences": list })))
}

async fn category_index_action(call: Call, user_id_raw: String, lookup: CcLookup) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (_uid, cc) = match load_cc(&call, me, &user_id_raw, &lookup).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let policies = ensure_all_policies(&call, &cc).await?;
    let mut seen = HashSet::new();
    let mut cats = Vec::new();
    for (_, n) in &policies {
        if let Some(c) = n.category.as_deref() {
            let slug = rails_slug(c);
            if seen.insert(slug.clone()) {
                cats.push(Value::String(slug));
            }
        }
    }
    Ok(call.json(json!({ "categories": cats })))
}

async fn show_action(
    call: Call,
    user_id_raw: String,
    lookup: CcLookup,
    notification_raw: String,
) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (_uid, cc) = match load_cc(&call, me, &user_id_raw, &lookup).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(notif) = find_notification_by_param(pool, &notification_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let freq = default_frequency_for_category(notif.category.as_deref());
    let row = db::insert_notification_policy_if_missing(
        pool,
        cc.id,
        notif.id,
        freq,
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(json!({ "notification_preferences": [policy_json(&row.frequency, &notif)] })))
}

/// Extract `notification_preferences[frequency]` (`None` when key absent/null;
/// raises Ruby `NoMethodError`/`TypeError` when `notification_preferences` itself is missing/invalid).
fn extract_single_frequency(call: &Call) -> Result<Option<String>, Fallback> {
    let pref = match call.params.value("notification_preferences") {
        Some(Param::List(list)) => list.first(),
        Some(other) => Some(other),
        None => None,
    };
    match pref {
        None | Some(Param::Null) => Err(Fallback::nil_method("[]")),
        Some(Param::Hash(h)) => match h.get("frequency") {
            None | Some(Param::Null) => Ok(None),
            Some(p) => Ok(Some(p.text().unwrap_or("").to_string())),
        },
        Some(Param::Str(_) | Param::List(_)) => Err(Fallback::raised(
            "TypeError",
            "no implicit conversion of Symbol into Integer".into(),
        )),
        Some(other) => Err(Fallback::no_method_on("[]", other)),
    }
}

/// `np.save!` with a frequency outside `VALID_FREQS`: the API's
/// `RecordInvalid` rescue, a 422 with the presence and inclusion errors.
fn invalid_frequency(call: &Call, freq: &str) -> Option<Response> {
    if VALID_FREQS.contains(&freq) {
        return None;
    }
    let mut errors = Vec::with_capacity(2);
    if freq.trim().is_empty() {
        errors.push(json!({ "field": "frequency", "message": "can't be blank", "error_code": "blank" }));
    }
    errors.push(json!({ "field": "frequency", "message": "is not included in the list", "error_code": "inclusion" }));
    Some(call.error(ApiError::Json(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errors }))))
}

async fn update_action(call: Call, lookup: CcLookup, notification_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (_uid, cc) = match load_cc(&call, me, "self", &lookup).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let freq = extract_single_frequency(&call)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(notif) = find_notification_by_param(pool, &notification_raw).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let row = match freq {
        Some(freq) => {
            if let Some(res) = invalid_frequency(&call, &freq) {
                return Ok(res);
            }
            db::upsert_notification_policy(pool, cc.id, notif.id, &freq, call.ctx.clock.now_naive())
                .await?
        }
        None => {
            let def = default_frequency_for_category(notif.category.as_deref());
            db::insert_notification_policy_if_missing(
                pool,
                cc.id,
                notif.id,
                def,
                call.ctx.clock.now_naive(),
            )
            .await?
        }
    };
    Ok(call.json(json!({ "notification_preferences": [policy_json(&row.frequency, &notif)] })))
}

async fn update_category_action(call: Call, lookup: CcLookup, category_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (_uid, cc) = match load_cc(&call, me, "self", &lookup).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let freq = extract_single_frequency(&call)?.unwrap_or_default();
    let category = parse_category(&category_raw);
    let pool = call.ctx.app.db.default_pool();
    let matching: Vec<db::NotificationRow> = db::list_all_notifications(pool)
        .await?
        .into_iter()
        .filter(|n| n.category.as_deref() == Some(category.as_str()))
        .collect();
    if matching.is_empty() {
        return Ok(call.error(ApiError::NotFound));
    }
    // the first policy's `save!` fails before anything is written
    if let Some(res) = invalid_frequency(&call, &freq) {
        return Ok(res);
    }
    let now = call.ctx.clock.now_naive();
    let mut out = Vec::with_capacity(matching.len());
    for notif in &matching {
        let row = db::upsert_notification_policy(pool, cc.id, notif.id, &freq, now).await?;
        out.push(policy_json(&row.frequency, notif));
    }
    Ok(call.json(json!({ "notification_preferences": out })))
}

async fn update_all_action(call: Call, lookup: CcLookup) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let (_uid, cc) = match load_cc(&call, me, "self", &lookup).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pairs: Vec<(Option<String>, Option<String>)> = match call.params.value("notification_preferences") {
        Some(Param::Hash(h)) => {
            let mut v = Vec::new();
            for (k, val) in h {
                let Param::Hash(vh) = val else {
                    return Err(Fallback::raised(
                        "TypeError",
                        format!("no implicit conversion of {} into Hash", crate::api::raised::receiver(val)),
                    ));
                };
                let f = match vh.get("frequency") {
                    None | Some(Param::Null) => None,
                    Some(p) => Some(p.text().unwrap_or("").to_string()),
                };
                v.push((Some(k.clone()), f));
            }
            v
        }
        Some(Param::List(list)) => {
            let mut v = Vec::new();
            for item in list {
                let Param::Hash(ih) = item else {
                    return match item {
                        Param::Null => Err(Fallback::nil_method("[]")),
                        Param::Str(_) | Param::List(_) => Err(Fallback::raised(
                            "TypeError",
                            "no implicit conversion of Symbol into Integer".into(),
                        )),
                        other => Err(Fallback::no_method_on("[]", other)),
                    };
                };
                let name = match ih.get("notification") {
                    None | Some(Param::Null) => None,
                    Some(p) => Some(p.text().unwrap_or("").to_string()),
                };
                let f = match ih.get("frequency") {
                    None | Some(Param::Null) => None,
                    Some(p) => Some(p.text().unwrap_or("").to_string()),
                };
                v.push((name, f));
            }
            v
        }
        None | Some(Param::Null) => return Err(Fallback::nil_method("to_unsafe_h")),
        Some(other) => return Err(Fallback::no_method_on("to_unsafe_h", other)),
    };
    let pool = call.ctx.app.db.default_pool();
    let all_notifs = db::list_all_notifications(pool).await?;
    let now = call.ctx.clock.now_naive();
    // `preferences.map { find_or_update_for }`: each one saves before the
    // next is looked at, so a later 404 or 422 keeps the earlier saves
    let mut out = Vec::with_capacity(pairs.len());
    for (name_opt, freq_opt) in pairs {
        let Some(name) = name_opt else {
            return Err(if out.is_empty() {
                Fallback::nil_method("titleize")
            } else {
                Fallback::after_write(crate::after_write::RubyError {
                    class: "NoMethodError",
                    message: "undefined method 'titleize' for nil".into(),
                })
            });
        };
        let target = if name == "Confirm SMS Communication Channel" {
            name.clone()
        } else {
            rails_titleize(&name)
        };
        let Some(notif) = all_notifs.iter().find(|n| n.name == target) else {
            return Ok(call.error(ApiError::NotFound));
        };
        let row = match freq_opt {
            Some(freq) => {
                if let Some(res) = invalid_frequency(&call, &freq) {
                    return Ok(res);
                }
                db::upsert_notification_policy(pool, cc.id, notif.id, &freq, now).await?
            }
            None => {
                let def = default_frequency_for_category(notif.category.as_deref());
                db::insert_notification_policy_if_missing(pool, cc.id, notif.id, def, now).await?
            }
        };
        out.push(policy_json(&row.frequency, notif));
    }
    Ok(call.json(json!({ "notification_preferences": out })))
}
