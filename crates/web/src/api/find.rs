//! `Api#api_find` for the callers that take SIS-style ids: `Api.sis_parse_id`
//! and the `SIS_MAPPINGS` lookups.
//!
//! Probed on the Rails test server (one shard, `switchman_shards` empty):
//! `api_find` matches a plain id only against `ID_REGEX` (digits), so `0~4`,
//! `1~4`, an id on another shard (`10000000000004`) and an id past i64 are all
//! `RecordNotFound`. Several rows for one SIS id resolve to the lowest id:
//! `.first` on the unordered relation orders by the primary key.

use canvas_db::api_find::{CourseColumn, SisTable, UserColumn, course_id_by, sis_id_by, user_id_by};
use canvas_db::PgPool;
use canvas_core::id::IDS_PER_SHARD;

use super::raised::db_err;
use super::{Call, Fallback};

/// What `Api.sis_parse_id` makes of a raw id.
#[derive(Debug, PartialEq, Eq)]
enum Parsed {
    /// `ID_REGEX`: the `id` column. `None` for an id no row can have (another
    /// shard, past i64).
    Id(Option<i64>),
    /// `[sis_column, sis_id]`: `sis_*`/`lti_*` (or `hex:` of one), or `uuid`.
    Column(String, String),
    /// `[nil, nil]`: the relation is `none`.
    Nothing,
    /// A `hex:` value that isn't UTF-8: Rails binds raw bytes Rust can't.
    Binary,
    /// 19 digits past i64: Rails raises `ActiveModel::RangeError` (a 500).
    Overflow,
}

/// `String#strip`: ASCII whitespace and NUL.
fn ruby_strip(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r' | '\0'))
}

/// `(lti_[\w_]+|sis_[\w_]+)` followed by `:`, returning the column name.
fn sis_column(s: &str) -> Option<(&str, &str)> {
    let (name, rest) = s.split_once(':')?;
    let ok = (name.starts_with("lti_") || name.starts_with("sis_"))
        && name.len() > 4
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    ok.then_some((name, rest))
}

fn sis_parse_id(raw: &str) -> Parsed {
    let id = ruby_strip(raw);
    // /\Ahex:(lti_[\w_]+|sis_[\w_]+):(([0-9A-Fa-f]{2})+)\z/
    if let Some((name, hex)) = id.strip_prefix("hex:").and_then(sis_column)
        && !hex.is_empty()
        && hex.len() % 2 == 0
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        let bytes: Vec<u8> =
            (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0)).collect();
        return match String::from_utf8(bytes) {
            Ok(v) => Parsed::Column(name.to_string(), v),
            Err(_) => Parsed::Binary,
        };
    }
    // /\A(lti_[\w_]+|sis_[\w_]+):(.+)\z/ (`.` stops at a newline)
    if let Some((name, value)) = sis_column(id) {
        if !value.is_empty() && !value.contains('\n') {
            return Parsed::Column(name.to_string(), value.to_string());
        }
        return Parsed::Nothing;
    }
    // ID_REGEX = /\A\d{1,19}\z/
    if !id.is_empty() && id.len() <= 19 && id.bytes().all(|b| b.is_ascii_digit()) {
        return match id.parse::<i64>() {
            Ok(n) => Parsed::Id((n < IDS_PER_SHARD).then_some(n)),
            Err(_) => Parsed::Overflow,
        };
    }
    // UUID_REGEX = /\Auuid:([\w|-]{36,})\z/
    if let Some(v) = id.strip_prefix("uuid:")
        && v.len() >= 36
        && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'|')
    {
        return Parsed::Column("uuid".to_string(), v.to_string());
    }
    Parsed::Nothing
}

/// The lowest id of a lookup, or `RecordNotFound`.
fn first(ids: Vec<i64>) -> Option<i64> {
    ids.into_iter().min()
}

/// `api_find(Course, raw)` to a course id: `Ok(None)` is the `RecordNotFound`.
pub async fn course_id(call: &Call, raw: &str) -> Result<Option<i64>, Fallback> {
    course_id_in(&call.ctx, raw).await
}

/// [`course_id`] for a page handler, which has a `Ctx` but no `Call`.
pub async fn course_id_in(ctx: &crate::ctx::Ctx, raw: &str) -> Result<Option<i64>, Fallback> {
    let (name, value) = match sis_parse_id(raw) {
        Parsed::Id(id) => return Ok(id),
        Parsed::Nothing => return Ok(None),
        Parsed::Binary => return Err(Fallback("api_find with a binary hex id")),
        Parsed::Overflow => return Err(Fallback("api_find id past i64")),
        Parsed::Column(n, v) => (n, v),
    };
    let column = match name.as_str() {
        "sis_course_id" => CourseColumn::SisSourceId,
        "sis_integration_id" => CourseColumn::IntegrationId,
        "lti_context_id" => CourseColumn::LtiContextId,
        "uuid" => CourseColumn::Uuid,
        _ => return Ok(None),
    };
    let pool = ctx.app.db.default_pool();
    Ok(first(course_id_by(pool, column, &value, ctx.domain_root_account.id).await.map_err(db_err)?))
}

/// `api_find(User, raw)` to a user id, `Ok(None)` being the `RecordNotFound`.
/// `self` is `current_user` (none when logged out). Takes a pool and root
/// account rather than a `Call` so authentication can use it.
pub async fn user_id(
    pool: &PgPool,
    root_account_id: i64,
    current_user: Option<i64>,
    raw: &str,
) -> Result<Option<i64>, UserFindError> {
    if raw == "self"
        && let Some(id) = current_user
    {
        return Ok(Some(id));
    }
    let (name, value) = match sis_parse_id(raw) {
        Parsed::Id(id) => return Ok(id),
        Parsed::Nothing => return Ok(None),
        Parsed::Binary => return Err(UserFindError::Unported("api_find with a binary hex id")),
        Parsed::Overflow => return Err(UserFindError::Unported("api_find id past i64")),
        Parsed::Column(n, v) => (n, v),
    };
    let column = match name.as_str() {
        "sis_user_id" => UserColumn::SisUserId,
        "sis_login_id" => UserColumn::SisLoginId,
        "sis_integration_id" => UserColumn::SisIntegrationId,
        "lti_context_id" | "lti_1_1_id" => UserColumn::LtiContextId,
        "lti_1_3_id" => UserColumn::LtiId,
        "lti_user_id" => UserColumn::LtiUserId,
        "uuid" => UserColumn::Uuid,
        _ => return Ok(None),
    };
    let ids = user_id_by(pool, column, &value, root_account_id).await.map_err(UserFindError::Db)?;
    Ok(first(ids))
}

#[derive(Debug)]
pub enum UserFindError {
    Db(canvas_db::Error),
    Unported(&'static str),
}

impl From<UserFindError> for Fallback {
    fn from(e: UserFindError) -> Self {
        match e {
            UserFindError::Db(e) => db_err(e),
            UserFindError::Unported(why) => Fallback(why),
        }
    }
}

impl From<UserFindError> for crate::ctx::CtxError {
    fn from(e: UserFindError) -> Self {
        match e {
            UserFindError::Db(db) => crate::ctx::CtxError::Db(db),
            UserFindError::Unported(why) => crate::ctx::CtxError::Unsupported(why),
        }
    }
}

/// `api_find(Account, raw)`'s id (`Ok(None)`: `RecordNotFound`). `self` is
/// the domain root account; `default` and `site_admin` still go to Rails.
pub async fn account_id(ctx: &crate::ctx::Ctx, raw: &str) -> Result<Option<i64>, Fallback> {
    match raw {
        "self" => return Ok(Some(ctx.domain_root_account.id)),
        "default" | "site_admin" => return Err(Fallback("account context by special id")),
        _ => {}
    }
    sis_table_id(ctx, SisTable::Accounts, raw).await
}

/// `api_find(Group, raw)`'s id (`Ok(None)`: `RecordNotFound`).
pub async fn group_id(ctx: &crate::ctx::Ctx, raw: &str) -> Result<Option<i64>, Fallback> {
    sis_table_id(ctx, SisTable::Groups, raw).await
}

async fn sis_table_id(ctx: &crate::ctx::Ctx, table: SisTable, raw: &str) -> Result<Option<i64>, Fallback> {
    let (name, value) = match sis_parse_id(raw) {
        Parsed::Id(id) => return Ok(id),
        Parsed::Nothing => return Ok(None),
        Parsed::Binary => return Err(Fallback("api_find with a binary hex id")),
        Parsed::Overflow => return Err(Fallback("api_find id past i64")),
        Parsed::Column(n, v) => (n, v),
    };
    let pool = ctx.app.db.default_pool();
    let ids = sis_id_by(pool, table, &name, &value, ctx.domain_root_account.id).await.map_err(db_err)?;
    Ok(ids.and_then(first))
}

/// `api_find`'s id for a numeric-only caller: the plain id, or `Ok(None)`
/// for anything `sis_parse_id` doesn't read as one. SIS-style ids still go to
/// Rails; use [`account_id`] or [`group_id`] to look those up.
pub fn plain_id(raw: &str) -> Result<Option<i64>, Fallback> {
    match sis_parse_id(raw) {
        Parsed::Id(id) => Ok(id),
        Parsed::Column(..) | Parsed::Binary => Err(Fallback("api_find with a sis id")),
        Parsed::Overflow => Err(Fallback("api_find id past i64")),
        Parsed::Nothing => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each form from the Rails probe (`api_find(Course, raw)` on one shard).
    #[test]
    fn parses_like_rails() {
        let col = |n: &str, v: &str| Parsed::Column(n.into(), v.into());
        assert_eq!(sis_parse_id("4"), Parsed::Id(Some(4)));
        assert_eq!(sis_parse_id(" 4 "), Parsed::Id(Some(4)));
        assert_eq!(sis_parse_id("0~4"), Parsed::Nothing);
        assert_eq!(sis_parse_id("1~4"), Parsed::Nothing);
        assert_eq!(sis_parse_id("10000000000004"), Parsed::Id(None));
        assert_eq!(sis_parse_id("40000000000000000000"), Parsed::Nothing);
        assert_eq!(sis_parse_id("9999999999999999999"), Parsed::Overflow);
        assert_eq!(sis_parse_id("9223372036854775807"), Parsed::Id(None));
        assert_eq!(sis_parse_id("-1"), Parsed::Nothing);
        assert_eq!(sis_parse_id("+1"), Parsed::Nothing);
        assert_eq!(sis_parse_id("sis_course_id:dup"), col("sis_course_id", "dup"));
        assert_eq!(sis_parse_id("hex:sis_course_id:647570"), col("sis_course_id", "dup"));
        assert_eq!(sis_parse_id("hex:sis_course_id:zz"), Parsed::Nothing);
        assert_eq!(sis_parse_id("hex:sis_course_id:ff"), Parsed::Binary);
        assert_eq!(sis_parse_id("sis_course_id:"), Parsed::Nothing);
        assert_eq!(sis_parse_id("sis_:x"), Parsed::Nothing);
        assert_eq!(sis_parse_id("sis_bogus:x"), col("sis_bogus", "x"));
        assert_eq!(sis_parse_id("sis_user_id:a:b"), col("sis_user_id", "a:b"));
        assert_eq!(sis_parse_id(&format!("uuid:{}", "a".repeat(36))), col("uuid", &"a".repeat(36)));
        assert_eq!(sis_parse_id("uuid:short"), Parsed::Nothing);
    }
}
