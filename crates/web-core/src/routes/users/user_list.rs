//! The part of `routes::users::user_list` other areas use; the rest is in
//! rust/crates/web-users/src/routes/users/user_list.rs.

use std::sync::LazyLock;

use canvas_db::users_rows as db;
use regex::Regex;
use serde_json::{Value, json};

use crate::api::{Fallback, Param};

/// One parsed address: `{ name:, address:, type: }`.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedAddr {
    pub name: Option<String>,
    pub address: String,
    pub kind: &'static str,
}

/// `@addresses` and `@errors` after `parse_list`.
#[derive(Debug, Default)]
pub struct Parsed {
    pub addrs: Vec<ParsedAddr>,
    pub errors: Vec<Value>,
}

// Ruby's `\s`, `\S`, `\d` and `\w` are ASCII-only on a UTF-8 string.
pub static SMS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^(?:[^0-9A-Za-z_]*[0-9][^0-9A-Za-z_]*){10}$").expect("sms regex"));
pub static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^(?:"(.*?[^\\])"|'(.*?[^\\])')[ \t\n\x0b\x0c\r]*<([^ \t\n\x0b\x0c\r]+?@[^ \t\n\x0b\x0c\r]+?)>"#)
        .expect("quoted regex")
});
pub static NAMED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[ \t\n\x0b\x0c\r]*(.+?)[ \t\n\x0b\x0c\r]*<([^ \t\n\x0b\x0c\r]+?@[^ \t\n\x0b\x0c\r]+?)>").expect("named regex")
});
pub static BRACKETED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<([^ \t\n\x0b\x0c\r]+?@[^ \t\n\x0b\x0c\r]+?)>").expect("bracketed regex"));
pub static BARE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([^ \t\n\x0b\x0c\r]+?@[^ \t\n\x0b\x0c\r]+)").expect("bare regex"));
pub static UNQUOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\\(["'])"#).expect("unquote regex"));
// `Pseudonym`'s `unique_id` format, `/\A[[:print:]]+\z/`: Onigmo's print is
// graph (no space, control, unassigned or surrogate) plus Space_Separator;
// a Rust string holds no surrogates
pub static PRINT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A(?:[^\s\p{Cc}\p{Cn}]|\p{Zs})+\z").expect("print regex"));

/// Ruby's `\s` (ASCII only).
pub fn rb_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r')
}

/// Ruby `String#strip` (whitespace and NUL).
pub fn rb_strip(s: &str) -> &str {
    s.trim_matches(|c: char| rb_space(c) || c == '\0')
}

/// `UserList::Parsing#parse_email`: `[name, address]` or `nil`.
pub fn parse_email(email: &str) -> Option<(Option<String>, String)> {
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
pub fn parse_single_user(path: &str, out: &mut Parsed) {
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
pub fn parse_list(list: Option<&Param>, nil_ok: bool) -> Result<Parsed, Fallback> {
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
pub fn parse_str(list_in: &str, out: &mut Parsed) {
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

/// `Pseudonym.by_unique_id`'s `Pseudonym.normalize` for the addresses.
pub fn normalized_unique_ids(addrs: &[String]) -> Result<Vec<String>, crate::routes::auth::crypto::ProhibitedCodepoint> {
    addrs.iter().map(|a| crate::routes::auth::crypto::normalize_unique_id(a)).collect()
}

/// `String#casecmp?` (Unicode case folding; Rust's lowercase mapping agrees
/// on everything but the few multi-character foldings).
pub fn casecmp(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// `SisPseudonym.for(user, root_account, type: :trusted, require_sis: false)`
/// with `user.pseudonyms` preloaded: the user's logins in the root account,
/// then in the trusted accounts, each sorted by `SisPseudonym.collation_key`
/// (workflow state, SIS ids first, the ICU key of the login, position),
/// skipping deleted ones.
pub async fn trusted_pseudonym(
    pool: &canvas_db::PgPool,
    user_id: i64,
    root_id: i64,
    trusted: &[i64],
) -> Result<Option<db::UserListPseudonym>, Fallback> {
    let mut logins = db::user_list_pseudonyms(pool, user_id).await?;
    logins.retain(|p| p.workflow_state != "deleted");
    let mut keyed = Vec::with_capacity(logins.len());
    for p in logins {
        let key = canvas_core::icu_collation::sort_key(&p.unique_id);
        keyed.push(((p.workflow_state.clone(), p.sis_user_id.is_none(), key, p.position), p));
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    // the home account, then `root_account.trusted_account_ids`
    let home = keyed.iter().find(|(_, p)| p.account_id == root_id);
    let other = || keyed.iter().find(|(_, p)| trusted.contains(&p.account_id));
    Ok(home.or_else(other).map(|(_, p)| p.clone()))
}
