//! `UserList` (lib/user_list.rb), the v1 resolver behind `user_lists#create`
//! without `v2`, `accounts#add_account_user` and group invitations, on one
//! shard with `GlobalLookups` off.

use canvas_db::users_rows as db;
use serde_json::{Map, Value, json};

use super::user_list::{casecmp, normalized_unique_ids, parse_list};
use crate::api::{Fallback, Param};

/// `UserList`'s `search_method`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Open,
    Closed,
    Preferred,
}

/// One `@addresses` entry after `resolve`, as the hash Rails builds.
pub(crate) struct Resolved {
    pub(crate) name: Option<String>,
    pub(crate) address: String,
    pub(crate) kind: &'static str,
    pub(crate) user_id: Option<i64>,
    map: Map<String, Value>,
}

impl Resolved {
    fn from_map(map: Map<String, Value>) -> Resolved {
        let kind = match map.get("type").and_then(Value::as_str) {
            Some("sms") => "sms",
            Some("email") => "email",
            _ => "pseudonym",
        };
        Resolved {
            name: map.get("name").and_then(Value::as_str).map(str::to_string),
            address: map.get("address").and_then(Value::as_str).unwrap_or_default().to_string(),
            kind,
            user_id: map.get("user_id").and_then(Value::as_i64),
            map,
        }
    }
}

pub(crate) struct UserList {
    pub(crate) addresses: Vec<Resolved>,
    duplicates: Vec<Value>,
    errors: Vec<Value>,
}

impl UserList {
    /// `UserList#as_json`: `users` without `shard`.
    pub(crate) fn json(&self) -> Value {
        let users: Vec<Value> = self
            .addresses
            .iter()
            .map(|a| {
                let mut m = a.map.clone();
                m.shift_remove("shard");
                Value::Object(m)
            })
            .collect();
        json!({ "users": users, "duplicates": self.duplicates, "errored_users": self.errors })
    }
}

/// `Shard.current.as_json`: `Switchman::DefaultShard` names the schema; a
/// real default row is an ActiveRecord with its root (`include_root_in_json`).
async fn shard_json(pool: &canvas_db::PgPool) -> Result<Value, Fallback> {
    let Some(row) = canvas_db::shards::default_shard_row(pool).await? else {
        return Ok(json!({ "name": "public" }));
    };
    let settings = match row.settings.as_deref() {
        None => json!({}),
        Some(raw) => crate::api::raised::yaml_json_utc(&crate::api::raised::yaml(raw)?)?,
    };
    Ok(json!({ "shard": {
        "id": row.id,
        // `Shard#name` falls back to the database server's `shard_name`
        "name": row.name.as_deref().unwrap_or("public"),
        "database_server_id": row.database_server_id,
        "default": true,
        "settings": settings,
        "delayed_jobs_shard_id": row.delayed_jobs_shard_id,
        "created_at": canvas_serializers::time(Some(row.created_at)),
        "updated_at": canvas_serializers::time(Some(row.updated_at)),
        "block_stranded": row.block_stranded,
        "jobs_held": row.jobs_held,
        "migrate_from_delayed_jobs_shard_id": row.migrate_from_delayed_jobs_shard_id,
    }}))
}

fn has_user(a: &Map<String, Value>) -> bool {
    a.get("user_id").is_some_and(Value::is_number)
}

fn non_unique(a: &mut Map<String, Value>) {
    a.insert("user_id".into(), Value::Bool(false));
    a.insert("details".into(), json!("non_unique"));
    a.shift_remove("name");
    a.shift_remove("shard");
}

/// `UserList.new(list, root_account:, search_method:)` for `:preferred` or
/// `:closed`, the root account the only one searched.
pub(crate) async fn resolve(
    pool: &canvas_db::PgPool,
    root_id: i64,
    preferred: bool,
    list: Option<&Param>,
) -> Result<UserList, Fallback> {
    let mode = if preferred { Mode::Preferred } else { Mode::Closed };
    resolve_in(pool, root_id, &[root_id], mode, false, list).await
}

/// `UserList.new(list, root_account:, search_method:, current_user:)`:
/// `account_ids` is `all_account_ids` (the root, then trusted accounts the
/// user may search), `unretired` is `allow_unconfirmed_users_in_user_list`.
pub(crate) async fn resolve_in(
    pool: &canvas_db::PgPool,
    root_id: i64,
    account_ids: &[i64],
    mode: Mode,
    unretired: bool,
    list: Option<&Param>,
) -> Result<UserList, Fallback> {
    let parsed = parse_list(list, true)?;
    let shard = shard_json(pool).await?;
    let mut errors = parsed.errors;
    let mut addrs: Vec<Map<String, Value>> = parsed
        .addrs
        .into_iter()
        .map(|a| {
            let mut m = Map::new();
            m.insert("name".into(), json!(a.name));
            m.insert("address".into(), json!(a.address));
            m.insert("type".into(), json!(a.kind));
            m
        })
        .collect();
    let address = |a: &Map<String, Value>| a["address"].as_str().unwrap_or_default().to_string();

    // logins by unique_id or SIS id
    if !addrs.is_empty() {
        let raw: Vec<String> = addrs.iter().map(address).collect();
        let normalized = normalized_unique_ids(&raw)?;
        for login in db::user_list_v1_logins(pool, account_ids, &normalized, &raw).await? {
            for a in addrs.iter_mut() {
                let sis_match = login.sis_user_id.as_deref().is_some_and(|sis| {
                    a["address"].as_str() == Some(sis) || a.get("sis_user_id").and_then(Value::as_str) == Some(sis)
                });
                if !casecmp(a["address"].as_str().unwrap_or_default(), &login.address) && !sis_match {
                    continue;
                }
                if has_user(a) {
                    if a.get("account_id").and_then(Value::as_i64) == Some(root_id) {
                        continue;
                    }
                    if login.account_id != root_id && a.get("user_id").and_then(Value::as_i64) != Some(login.user_id) {
                        if a["type"] == "email" {
                            a.insert("type".into(), json!("pseudonym"));
                        }
                        non_unique(a);
                        continue;
                    }
                    a.shift_remove("details");
                }
                a.insert("address".into(), json!(login.address));
                a.insert("name".into(), json!(login.name));
                a.insert("user_id".into(), json!(login.user_id));
                a.insert("account_id".into(), json!(login.account_id));
                a.insert("sis_user_id".into(), json!(login.sis_user_id));
                a.insert("type".into(), json!("pseudonym"));
                a.insert("shard".into(), shard.clone());
            }
        }
    }

    // `:closed` and `:preferred` also look up email channels
    let emails: Vec<usize> = (0..addrs.len()).filter(|&i| addrs[i]["type"] == "email").collect();
    if mode != Mode::Open && !emails.is_empty() {
        let lower: Vec<String> = emails.iter().map(|&i| address(&addrs[i]).to_lowercase()).collect();
        for cc in db::user_list_v1_emails(pool, account_ids, &lower, unretired).await? {
            for &i in &emails {
                let a = &mut addrs[i];
                if !casecmp(a["address"].as_str().unwrap_or_default(), &cc.address) {
                    continue;
                }
                let state = a.get("workflow_state").and_then(Value::as_str).map(str::to_string);
                if state.as_deref() == Some("unconfirmed") && cc.workflow_state == "active" {
                    a.shift_remove("user_id");
                    a.shift_remove("details");
                    a.shift_remove("shard");
                }
                if state.as_deref() == Some("active") && cc.workflow_state == "unconfirmed" {
                    continue;
                }
                if a.contains_key("user_id")
                    && (a.get("user_id").and_then(Value::as_i64) != Some(cc.user_id) || !a.contains_key("shard"))
                {
                    non_unique(a);
                } else {
                    a.insert("address".into(), json!(cc.address));
                    a.insert("name".into(), json!(cc.name));
                    a.insert("user_id".into(), json!(cc.user_id));
                    a.insert("workflow_state".into(), json!(cc.workflow_state));
                    a.insert("shard".into(), shard.clone());
                }
            }
        }
    }

    // SMS numbers: `(xxx) xxx-xxxx`, then active channels starting with the digits
    let smses: Vec<usize> = (0..addrs.len()).filter(|&i| addrs[i]["type"] == "sms").collect();
    for &i in &smses {
        // `gsub(/[^\d\w]/, "")`
        let number: Vec<char> =
            address(&addrs[i]).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let part = |from: usize, len: usize| number.iter().skip(from).take(len).collect::<String>();
        addrs[i].insert("address".into(), json!(format!("({}) {}-{}", part(0, 3), part(3, 3), part(6, 4))));
    }
    if !smses.is_empty() {
        let digits_of = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
        let digits: Vec<String> = smses.iter().map(|&i| digits_of(&address(&addrs[i]))).collect();
        let scope = (mode == Mode::Closed).then_some(account_ids);
        for sms in db::user_list_v1_sms(pool, scope, &digits).await? {
            // `sms.delete(:address)[/\d+/]`
            let head: String = sms.address.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
            for &i in &smses {
                let a = &mut addrs[i];
                if digits_of(a["address"].as_str().unwrap_or_default()) != head {
                    continue;
                }
                if a.contains_key("user_id") {
                    // the block reads an undefined `login`
                    return Err(Fallback::raised(
                        "NameError",
                        "undefined local variable or method 'login' for an instance of UserList".into(),
                    ));
                }
                a.insert("name".into(), json!(sms.name));
                a.insert("user_id".into(), json!(sms.user_id));
                a.insert("shard".into(), shard.clone());
            }
        }
    }

    let mut kept: Vec<Map<String, Value>> = Vec::new();
    let mut duplicates = Vec::new();
    for mut a in addrs {
        for k in ["workflow_state", "account_id", "sis_user_id", "id"] {
            a.shift_remove(k);
        }
        let same_address = |kept: &[Map<String, Value>], a: &Map<String, Value>| {
            kept.iter().any(|k| casecmp(k["address"].as_str().unwrap_or_default(), a["address"].as_str().unwrap_or_default()))
        };
        if has_user(&a) {
            if kept.iter().any(|k| k.get("user_id") == a.get("user_id") && k.get("shard") == a.get("shard")) {
                duplicates.push(Value::Object(a));
            } else {
                kept.push(a);
            }
        } else if a["type"] == "email" && mode == Mode::Open {
            if same_address(&kept, &a) {
                duplicates.push(Value::Object(a));
            } else {
                kept.push(a);
            }
        } else if mode == Mode::Preferred && (a.get("details") == Some(&json!("non_unique")) || a["type"] == "email") {
            a.shift_remove("user_id");
            if same_address(&kept, &a) {
                duplicates.push(Value::Object(a));
            } else {
                kept.push(a);
            }
        } else {
            let details = a.get("details").cloned().unwrap_or_else(|| json!("not_found"));
            errors.push(json!({ "address": a["address"], "type": a["type"], "details": details }));
        }
    }
    Ok(UserList { addresses: kept.into_iter().map(Resolved::from_map).collect(), duplicates, errors })
}
