//! `UserList` (lib/user_list.rb), the v1 resolver behind `user_lists#create`
//! without `v2` and `accounts#add_account_user`.
//!
//! Single shard, no trusted accounts, and every address matches at most one
//! user; SMS numbers, open registration and non-ASCII addresses stay in Rails.

use canvas_db::users_rows as db;
use serde_json::{Map, Value, json};

use super::profile_api::{ParsedAddr, parse_single_user, parse_user_list_str, rb_strip};
use crate::api::{Fallback, Param};

/// One `@addresses` entry after `resolve`.
pub(crate) struct Resolved {
    pub(crate) name: Option<String>,
    pub(crate) address: String,
    pub(crate) kind: &'static str,
    pub(crate) user_id: Option<i64>,
}

impl Resolved {
    fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("name".into(), json!(self.name));
        m.insert("address".into(), json!(self.address));
        m.insert("type".into(), json!(self.kind));
        if let Some(id) = self.user_id {
            m.insert("user_id".into(), json!(id));
        }
        Value::Object(m)
    }
}

pub(crate) struct UserList {
    pub(crate) addresses: Vec<Resolved>,
    duplicates: Vec<Value>,
    errors: Vec<Value>,
}

impl UserList {
    /// `UserList#as_json`.
    pub(crate) fn json(&self) -> Value {
        json!({
            "users": self.addresses.iter().map(Resolved::json).collect::<Vec<_>>(),
            "duplicates": self.duplicates,
            "errored_users": self.errors,
        })
    }
}

/// `UserList.new(list, root_account:, search_method:)` with `preferred`
/// (`:preferred`) or `:closed`; the caller rules out `:open` and a viewer
/// whose site admin login would make the site admin account trusted.
pub(crate) async fn resolve(
    pool: &canvas_db::PgPool,
    root_id: i64,
    preferred: bool,
    list: Option<&Param>,
) -> Result<UserList, Fallback> {
    let (mut parsed, mut errors): (Vec<ParsedAddr>, Vec<Value>) = (Vec::new(), Vec::new());
    match list {
        Some(Param::List(items)) => {
            for item in items {
                let Some(t) = item.text() else {
                    return Err(Fallback("user_list non-text array item"));
                };
                parse_single_user(rb_strip(t), &mut parsed, &mut errors)?;
            }
        }
        Some(Param::Str(t)) => parse_user_list_str(t, &mut parsed, &mut errors)?,
        None | Some(Param::Null) => {}
        Some(_) => return Err(Fallback("user_list non-string/array param")),
    }
    if parsed.iter().any(|a| a.kind == "sms") {
        return Err(Fallback("user_list v1 sms"));
    }
    if parsed.iter().any(|a| !a.address.is_ascii()) {
        return Err(Fallback("user_list v1 non-ascii address"));
    }
    let mut addrs: Vec<Resolved> = parsed
        .into_iter()
        .map(|a| Resolved { name: a.name, address: a.address, kind: a.kind, user_id: None })
        .collect();

    // logins by unique_id or SIS id
    if !addrs.is_empty() {
        let raw: Vec<String> = addrs.iter().map(|a| a.address.clone()).collect();
        let lower: Vec<String> = raw.iter().map(|a| a.to_ascii_lowercase()).collect();
        for login in db::user_list_v1_logins(pool, root_id, &lower, &raw).await? {
            for a in addrs.iter_mut().filter(|a| {
                a.address.eq_ignore_ascii_case(&login.address)
                    || login.sis_user_id.as_deref() == Some(a.address.as_str())
            }) {
                if a.user_id.is_some() {
                    return Err(Fallback("user_list v1 address matching several logins"));
                }
                a.address = login.address.clone();
                a.name = login.name.clone();
                a.user_id = Some(login.user_id);
                a.kind = "pseudonym";
            }
        }
    }

    // `:closed` and `:preferred` also look up active email channels
    let emails: Vec<String> = addrs.iter().filter(|a| a.kind == "email").map(|a| a.address.to_ascii_lowercase()).collect();
    if !emails.is_empty() {
        for cc in db::user_list_v1_emails(pool, root_id, &emails).await? {
            for a in addrs.iter_mut().filter(|a| a.kind == "email" && a.address.eq_ignore_ascii_case(&cc.address)) {
                match a.user_id {
                    Some(u) if u != cc.user_id => return Err(Fallback("user_list v1 non-unique email")),
                    _ => {
                        a.address = cc.address.clone();
                        a.name = cc.name.clone();
                        a.user_id = Some(cc.user_id);
                    }
                }
            }
        }
    }

    let mut kept: Vec<Resolved> = Vec::new();
    let mut duplicates = Vec::new();
    for mut a in addrs {
        if let Some(uid) = a.user_id {
            if kept.iter().any(|k| k.user_id == Some(uid)) {
                // only `users` drops the `shard` a matched address carries
                let mut j = a.json();
                j["shard"] = json!({ "name": "public" });
                duplicates.push(j);
            } else {
                kept.push(a);
            }
        } else if preferred && a.kind == "email" {
            a.user_id = None;
            if kept.iter().any(|k| k.address.eq_ignore_ascii_case(&a.address)) {
                duplicates.push(a.json());
            } else {
                kept.push(a);
            }
        } else {
            errors.push(json!({ "address": a.address, "type": a.kind, "details": "not_found" }));
        }
    }
    // `Switchman::DefaultShard#as_json` names the schema; real shards stay in Rails
    if duplicates.iter().any(|d| d.get("shard").is_some()) && db::any_switchman_shard(pool).await? {
        return Err(Fallback("user_list v1 duplicate on a real shard"));
    }
    Ok(UserList { addresses: kept, duplicates, errors })
}
