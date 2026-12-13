//! `UserList::Parsing` (lib/user_list.rb) and `UserListV2`
//! (lib/user_list_v2.rb) on one shard, with `GlobalLookups` off.

use std::sync::LazyLock;

use canvas_db::users_rows as db;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::api::{Fallback, Param};

/// One parsed address: `{ name:, address:, type: }`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ParsedAddr {
    pub(crate) name: Option<String>,
    pub(crate) address: String,
    pub(crate) kind: &'static str,
}

/// `@addresses` and `@errors` after `parse_list`.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    pub(crate) addrs: Vec<ParsedAddr>,
    pub(crate) errors: Vec<Value>,
}

// Ruby's `\s`, `\S`, `\d` and `\w` are ASCII-only on a UTF-8 string.
static SMS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^(?:[^0-9A-Za-z_]*[0-9][^0-9A-Za-z_]*){10}$").expect("sms regex"));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^(?:"(.*?[^\\])"|'(.*?[^\\])')[ \t\n\x0b\x0c\r]*<([^ \t\n\x0b\x0c\r]+?@[^ \t\n\x0b\x0c\r]+?)>"#)
        .expect("quoted regex")
});
static NAMED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[ \t\n\x0b\x0c\r]*(.+?)[ \t\n\x0b\x0c\r]*<([^ \t\n\x0b\x0c\r]+?@[^ \t\n\x0b\x0c\r]+?)>").expect("named regex")
});
static BRACKETED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<([^ \t\n\x0b\x0c\r]+?@[^ \t\n\x0b\x0c\r]+?)>").expect("bracketed regex"));
static BARE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([^ \t\n\x0b\x0c\r]+?@[^ \t\n\x0b\x0c\r]+)").expect("bare regex"));
static UNQUOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\\(["'])"#).expect("unquote regex"));
// `Pseudonym`'s `unique_id` format, `/\A[[:print:]]+\z/`: Onigmo's print is
// graph (no space, control, unassigned or surrogate) plus Space_Separator;
// a Rust string holds no surrogates
static PRINT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A(?:[^\s\p{Cc}\p{Cn}]|\p{Zs})+\z").expect("print regex"));

/// Ruby's `\s` (ASCII only).
fn rb_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

/// Ruby `String#strip` (whitespace and NUL).
pub(crate) fn rb_strip(s: &str) -> &str {
    s.trim_matches(|c: char| rb_space(c) || c == '\0')
}

/// `UserList::Parsing#parse_email`: `[name, address]` or `nil`.
fn parse_email(email: &str) -> Option<(Option<String>, String)> {
    if let Some(c) = QUOTED.captures(email) {
        let a = c.get(1).or_else(|| c.get(2)).map_or("", |m| m.as_str());
        return Some((Some(UNQUOTE.replace_all(a, "$1").into_owned()), c[3].to_string()));
    }
    if let Some(c) = NAMED.captures(email) {
        return Some((Some(c[1].to_string()), c[2].to_string()));
    }
    if let Some(c) = BRACKETED.captures(email).or_else(|| BARE.captures(email)) {
        return Some((None, c[1].to_string()));
    }
    None
}

/// `UserList::Parsing#parse_single_user`.
fn parse_single_user(path: &str, out: &mut Parsed) {
    // `blank?`
    if path.chars().all(char::is_whitespace) {
        return;
    }
    if SMS.is_match(path) {
        out.addrs.push(ParsedAddr { name: None, address: path.into(), kind: "sms" });
        return;
    }
    if path.contains('@')
        && let Some((name, address)) = parse_email(path)
    {
        out.addrs.push(ParsedAddr { name, address, kind: "email" });
        return;
    }
    if PRINT.is_match(path) {
        out.addrs.push(ParsedAddr { name: None, address: path.into(), kind: "pseudonym" });
    } else {
        out.errors.push(json!({ "address": path, "details": "unparseable" }));
    }
}

/// `UserList::Parsing#parse_list`. `UserList` reads a missing list as `""`
/// (`nil_ok`); `UserListV2` calls `strip` on it.
pub(crate) fn parse_list(list: Option<&Param>, nil_ok: bool) -> Result<Parsed, Fallback> {
    let mut out = Parsed::default();
    match list {
        None | Some(Param::Null) if nil_ok => {}
        None => return Err(Fallback::nil_method("strip")),
        Some(Param::List(items)) => {
            // `list_in.map(&:strip)` before any parsing
            let mut paths = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Param::Str(t) => paths.push(rb_strip(t)),
                    other => return Err(Fallback::no_method_on("strip", other)),
                }
            }
            for p in paths {
                parse_single_user(p, &mut out);
            }
        }
        Some(Param::Str(t)) => parse_str(t, &mut out),
        Some(other) => return Err(Fallback::no_method_on("strip", other)),
    }
    Ok(out)
}

/// `parse_list` for a String.
fn parse_str(list_in: &str, out: &mut Parsed) {
    // strip, “” -> ", /\n+/ -> ",", /\s+/ -> " ", ; -> ","
    let mut norm = String::with_capacity(list_in.len() + 1);
    let mut prev_nl = false;
    let mut prev_ws = false;
    for c in rb_strip(list_in).chars() {
        let c = if c == '\u{201C}' || c == '\u{201D}' { '"' } else { c };
        if c == '\n' {
            if !prev_nl {
                norm.push(',');
            }
            (prev_nl, prev_ws) = (true, false);
        } else if rb_space(c) {
            if !prev_ws {
                norm.push(' ');
            }
            (prev_nl, prev_ws) = (false, true);
        } else {
            norm.push(if c == ';' { ',' } else { c });
            (prev_nl, prev_ws) = (false, false);
        }
    }
    norm.push(',');
    let chars: Vec<char> = norm.chars().collect();
    let quote_ends = |mut i: usize| loop {
        i += 1;
        if i >= chars.len() || chars[i] == '@' {
            return false;
        }
        if chars[i] == '"' {
            return true;
        }
    };
    let mut user_start = 0;
    let mut in_quotes = false;
    for (i, &c) in chars.iter().enumerate() {
        if in_quotes {
            if c == '"' {
                in_quotes = false;
            }
        } else if c == ',' {
            let line: String = chars[user_start..i].iter().collect();
            let line = rb_strip(&line);
            if !line.chars().all(char::is_whitespace) {
                parse_single_user(line, out);
            }
            user_start = i + 1;
        } else if c == '"' && quote_ends(i) {
            in_quotes = true;
        }
    }
}

/// `Pseudonym.by_unique_id`'s `Pseudonym.normalize` for the addresses, or a
/// fallback where RFC 4518 stringprep (NFKC, Unicode case folding,
/// prohibited code points) would be needed.
pub(crate) fn normalized_unique_ids(addrs: &[String]) -> Result<Vec<String>, Fallback> {
    addrs
        .iter()
        .map(|a| crate::routes::auth::crypto::normalize_unique_id_ascii(a).ok_or(Fallback("user_list non-ASCII login lookup")))
        .collect()
}

/// `String#casecmp?` (Unicode case folding; Rust's lowercase mapping agrees
/// on everything but the few multi-character foldings).
pub(crate) fn casecmp(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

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

/// `SisPseudonym.for(user, root_account, type: :trusted, require_sis: false)`
/// with `user.pseudonyms` preloaded: the user's logins in the root account,
/// then in the trusted accounts, each sorted by `SisPseudonym.collation_key`
/// (workflow state, SIS ids first, the ICU key of the login, position),
/// skipping deleted ones.
pub(crate) async fn trusted_pseudonym(
    pool: &canvas_db::PgPool,
    user_id: i64,
    root_id: i64,
    trusted: &[i64],
) -> Result<Option<db::UserListPseudonym>, Fallback> {
    let mut logins = db::user_list_pseudonyms(pool, user_id).await?;
    logins.retain(|p| p.workflow_state != "deleted");
    let mut keyed = Vec::with_capacity(logins.len());
    for p in logins {
        let key = canvas_core::icu_collation::collation_key(&p.unique_id).ok_or(Fallback("login outside the ICU table"))?;
        keyed.push(((p.workflow_state.clone(), p.sis_user_id.is_none(), key, p.position), p));
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    // the home account, then `root_account.trusted_account_ids`
    let home = keyed.iter().find(|(_, p)| p.account_id == root_id);
    let other = || keyed.iter().find(|(_, p)| trusted.contains(&p.account_id));
    Ok(home.or_else(other).map(|(_, p)| p.clone()))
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
