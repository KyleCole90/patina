//! `UserList::Parsing` (lib/user_list.rb) and `UserListV2`
//! (lib/user_list_v2.rb) on one shard, with `GlobalLookups` off.

pub use canvas_web_core::routes::users::user_list::*;

use canvas_db::users_rows as db;
use serde_json::{Map, Value, json};

use crate::api::{Fallback, Param};

/// `User.token(id, uuid)`.
fn user_token(id: i64, uuid: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(uuid.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{id}_{hex}")
}

/// What `UserListV2` searches by.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchType {
    UniqueId,
    SisUserId,
    CcPath,
}

/// `UserListV2.new(list, root_account:, search_type:, current_user:,
/// can_read_sis:).as_json`. `account_ids` is `all_account_ids`;
/// `unconfirmed` is `allow_unconfirmed_users_in_user_list` on the root.
/// `trusted` is `root_account.trusted_account_ids`, where `SisPseudonym`
/// looks after the root account.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn v2(
    pool: &canvas_db::PgPool,
    root_id: i64,
    trusted: &[i64],
    search_type: SearchType,
    can_read_sis: bool,
    unconfirmed: bool,
    account_ids: &[i64],
    list: Option<&Param>,
) -> Result<Value, Fallback> {
    let parsed = parse_list(list, false)?;
    let addresses: Vec<String> = parsed.addrs.iter().map(|a| a.address.clone()).collect();
    let (rows, lowercase) = match search_type {
        SearchType::UniqueId => {
            let normalized = normalized_unique_ids(&addresses.iter().map(|a| a.to_lowercase()).collect::<Vec<_>>())?;
            (db::user_list_v2_by_unique_id(pool, account_ids, &normalized).await?, true)
        }
        SearchType::SisUserId => (db::user_list_v2_by_sis_user_id(pool, account_ids, &addresses).await?, false),
        SearchType::CcPath => {
            let mut sms_paths = Vec::new();
            let mut sms_header = std::collections::HashMap::new();
            let mut email_paths = Vec::new();
            for a in &parsed.addrs {
                if a.kind == "sms" {
                    let header: String = a.address.chars().filter(char::is_ascii_digit).collect();
                    sms_header.insert(header.clone(), a.address.clone());
                    sms_paths.push(format!("{header}@%"));
                } else {
                    email_paths.push(a.address.to_lowercase());
                }
            }
            let mut out = Vec::new();
            let channels = db::user_list_v2_ccs(pool, &sms_paths, &email_paths, unconfirmed).await?;
            let ids: Vec<_> = channels.iter().map(|cc| cc.user_id).collect();
            let users: std::collections::HashMap<_, _> = canvas_db::serializer_rows::users(pool, &ids)
                .await?
                .into_iter()
                .map(|u| (u.id, u))
                .collect();
            for cc in channels {
                let Some(user) = users.get(&cc.user_id) else { continue };
                let Some(p) = trusted_pseudonym(pool, cc.user_id, root_id, trusted).await? else {
                    continue;
                };
                let address = if cc.path_type == "sms" {
                    // `sms_path_header_map[path.split("@").first]`
                    let head = cc.address.split('@').next().unwrap_or("");
                    match sms_header.get(head) {
                        Some(a) => a.clone(),
                        None => return Err(Fallback::nil_method("downcase")),
                    }
                } else {
                    cc.address
                };
                out.push(db::UserListMatchRow {
                    address,
                    user_id: cc.user_id,
                    user_uuid: user.uuid.clone().unwrap_or_default(),
                    account_id: p.account_id,
                    user_name: user.name.clone(),
                    account_name: p.account_name,
                });
            }
            (out, true)
        }
    };

    // `add_rows`: rows.uniq! { |r| r[1] } keeps the first match per user.
    let mut seen = std::collections::HashSet::new();
    let mut all = Vec::new();
    for r in rows {
        if !seen.insert(r.user_id) {
            continue;
        }
        let mut m = Map::new();
        m.insert("address".into(), json!(r.address));
        m.insert("user_id".into(), json!(r.user_id));
        m.insert("user_token".into(), json!(user_token(r.user_id, &r.user_uuid)));
        m.insert("user_name".into(), json!(r.user_name));
        m.insert("account_id".into(), json!(r.account_id));
        m.insert("account_name".into(), json!(r.account_name));
        all.push(m);
    }

    // `resolve_duplicates_and_missing`
    let key = |a: &str| if lowercase { a.to_lowercase() } else { a.to_string() };
    let mut grouped: indexmap::IndexMap<String, Vec<Map<String, Value>>> = indexmap::IndexMap::new();
    for r in all {
        grouped.entry(key(r["address"].as_str().unwrap_or(""))).or_default().push(r);
    }
    let mut resolved = Vec::new();
    let mut duplicates = Vec::new();
    for results in grouped.values() {
        // one shard: rows are unique on user_id, so a second row is another user
        if results.len() == 1 {
            resolved.push(Value::Object(results[0].clone()));
        } else {
            duplicates.push(results.clone());
        }
    }
    // `add_additional_data_for_duplicates`
    for set in &mut duplicates {
        for dup in set.iter_mut() {
            let uid = dup["user_id"].as_i64().unwrap_or_default();
            dup.insert("email".into(), json!(canvas_db::users::email(pool, uid).await?));
            if let Some(p) = trusted_pseudonym(pool, uid, root_id, trusted).await? {
                if can_read_sis {
                    dup.insert("sis_user_id".into(), json!(p.sis_user_id));
                }
                dup.insert("login_id".into(), json!(p.unique_id));
            }
        }
    }
    let mut missing = Vec::new();
    for a in &parsed.addrs {
        if grouped.contains_key(&key(&a.address)) {
            continue;
        }
        let mut m = Map::new();
        m.insert("address".into(), json!(a.address));
        m.insert("type".into(), json!(a.kind));
        if let Some(name) = &a.name {
            m.insert("user_name".into(), json!(name));
        }
        missing.push(Value::Object(m));
    }
    let duplicates: Vec<Value> =
        duplicates.into_iter().map(|s| Value::Array(s.into_iter().map(Value::Object).collect())).collect();
    Ok(json!({
        "users": resolved,
        "duplicates": duplicates,
        "missing": missing,
        "errors": parsed.errors,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> (Vec<ParsedAddr>, Vec<Value>) {
        let p = parse_list(Some(&Param::Str(s.into())), true).unwrap();
        (p.addrs, p.errors)
    }

    #[test]
    fn rfc_name_addr() {
        let (out, _) = parse(r#""Bob \"B\" Jones" <bob@example.com>, Ann Lee <ann@example.com>; <x@y.com>
carl@example.com 1234567890, login_name"#);
        let got: Vec<_> = out.iter().map(|a| (a.name.as_deref(), a.address.as_str(), a.kind)).collect();
        assert_eq!(
            got,
            vec![
                (Some(r#"Bob "B" Jones"#), "bob@example.com", "email"),
                (Some("Ann Lee"), "ann@example.com", "email"),
                (None, "x@y.com", "email"),
                (None, "carl@example.com", "email"),
                (None, "login_name", "pseudonym"),
            ]
        );
    }

    #[test]
    fn quoted_comma_and_sms() {
        let (out, _) = parse(r#""Doe, Jane" <jane@example.com>, (801) 555-1234"#);
        assert_eq!(out[0].name.as_deref(), Some("Doe, Jane"));
        assert_eq!(out[1], ParsedAddr { name: None, address: "(801) 555-1234".into(), kind: "sms" });
    }

    #[test]
    fn multi_line_items() {
        let items = Param::List(vec![Param::Str("abc\n801 555 1234".into()), Param::Str("a\nb".into()), Param::Str("josé".into())]);
        let p = parse_list(Some(&items), true).unwrap();
        assert_eq!(p.addrs[0].kind, "sms");
        assert_eq!(p.addrs[1].address, "josé");
        assert_eq!(p.errors, vec![json!({ "address": "a\nb", "details": "unparseable" })]);
    }
}
