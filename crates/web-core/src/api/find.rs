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
    /// A `hex:` value that isn't UTF-8: Rails binds raw bytes and Postgres raises `PG::Error`.
    Binary,
    /// 19 digits past i64: Rails raises `ActiveModel::RangeError` (a 500).
    Overflow(String),
}

fn range_error(val: &str) -> Fallback {
    Fallback::raised(
        "ActiveModel::RangeError",
        format!("{val} is out of range for ActiveModel::Type::Integer with limit 8 bytes"),
    )
}

pub fn binary_hex_error() -> Fallback {
    Fallback::raised(
        "ActiveRecord::StatementInvalid",
        "PG::Error: invalid multibyte character\n caused by invalid multibyte character\n".into(),
    )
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
            Err(_) => Parsed::Overflow(id.to_string()),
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
    course_lookup(ctx.app.db.default_pool(), ctx.domain_root_account.id, raw).await
}

pub async fn course_lookup(pool: &PgPool, root: i64, raw: &str) -> Result<Option<i64>, Fallback> {
    if let Some(global) = global_id(raw) {
        return canvas_db::shards::relative_id(pool, global).await.map_err(db_err);
    }
    let (name, value) = match sis_parse_id(raw) {
        Parsed::Id(id) => return Ok(id),
        Parsed::Nothing => return Ok(None),
        Parsed::Binary => return Err(binary_hex_error()),
        Parsed::Overflow(v) => return Err(range_error(&v)),
        Parsed::Column(n, v) => (n, v),
    };
    let Some(column) = course_column(&name) else {
        return Ok(None);
    };
    Ok(first(course_id_by(pool, column, &value, root).await.map_err(db_err)?))
}

fn course_column(name: &str) -> Option<CourseColumn> {
    Some(match name {
        "sis_course_id" => CourseColumn::SisSourceId,
        "sis_integration_id" => CourseColumn::IntegrationId,
        "lti_context_id" => CourseColumn::LtiContextId,
        "uuid" => CourseColumn::Uuid,
        _ => return None,
    })
}

/// `Api.map_ids(ids, Course, ...)`. Numeric ids are passed through to
/// the job without a database lookup, including ids beyond bigint range.
pub async fn map_course_ids(call: &Call, raw: &[&str]) -> Result<Vec<u64>, Fallback> {
    let mut numeric = indexmap::IndexSet::new();
    let mut columns: Vec<(CourseColumn, Vec<String>)> = Vec::new();
    for id in raw {
        match sis_parse_id(id) {
            Parsed::Id(_) | Parsed::Overflow(_) => {
                // ID_REGEX allows at most 19 decimal digits.
                numeric.insert(ruby_strip(id).parse::<u64>().expect("19 digits fit u64"));
            }
            Parsed::Column(name, value) => {
                let Some(column) = course_column(&name) else { continue };
                if let Some((_, values)) = columns.iter_mut().find(|(c, _)| *c == column) {
                    values.push(value);
                } else {
                    columns.push((column, vec![value]));
                }
            }
            Parsed::Binary => return Err(binary_hex_error()),
            Parsed::Nothing => {}
        }
    }
    let pool = call.ctx.app.db.default_pool();
    let found = canvas_db::api_find::mapped_course_ids(pool, call.ctx.domain_root_account.id, &columns)
        .await
        .map_err(db_err)?;
    numeric.extend(found.into_iter().map(|id| id as u64));
    Ok(numeric.into_iter().collect())
}

/// api_find(Assignment.active or course.assignments, raw).
pub async fn assignment_id(
    call: &Call,
    raw: &str,
    course: Option<i64>,
    active: bool,
) -> Result<Option<i64>, Fallback> {
    if let Some(global) = global_id(raw) {
        return canvas_db::shards::relative_id(call.ctx.app.db.default_pool(), global).await.map_err(db_err);
    }
    use canvas_db::api_find::{AssignmentKey, assignment_id_by};
    let key = match sis_parse_id(raw) {
        Parsed::Id(id) => return Ok(id),
        Parsed::Nothing => return Ok(None),
        Parsed::Binary => return Err(binary_hex_error()),
        Parsed::Overflow(v) => return Err(range_error(&v)),
        Parsed::Column(n, v) => match n.as_str() {
            "sis_assignment_id" => AssignmentKey::Sis(v),
            "lti_context_id" => AssignmentKey::Lti(v),
            _ => return Ok(None),
        },
    };
    assignment_id_by(call.ctx.app.db.default_pool(), key, call.ctx.domain_root_account.id, course, active)
        .await.map_err(db_err)
}

/// ApplicationController#get_context uses Course instead of Course.active
/// for an InstAccess token. Authorization still runs on the loaded course.
pub fn includes_deleted_courses(ctx: &crate::ctx::Ctx) -> bool {
    matches!(ctx.login.as_ref().map(|l| &l.source), Some(crate::Source::InstAccess))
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
    if let Some(global) = global_id(raw) {
        return canvas_db::shards::relative_id(pool, global).await.map_err(UserFindError::Db);
    }
    if raw == "self"
        && let Some(id) = current_user
    {
        return Ok(Some(id));
    }
    let (name, value) = match sis_parse_id(raw) {
        Parsed::Id(id) => return Ok(id),
        Parsed::Nothing => return Ok(None),
        Parsed::Binary => return Err(UserFindError::BinaryHex),
        Parsed::Overflow(v) => return Err(UserFindError::RangeError(v)),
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
    BinaryHex,
    RangeError(String),
}

impl From<UserFindError> for Fallback {
    fn from(e: UserFindError) -> Self {
        match e {
            UserFindError::Db(e) => db_err(e),
            UserFindError::BinaryHex => binary_hex_error(),
            UserFindError::RangeError(v) => range_error(&v),
        }
    }
}

impl From<UserFindError> for crate::ctx::CtxError {
    fn from(e: UserFindError) -> Self {
        match e {
            UserFindError::Db(db) => crate::ctx::CtxError::Db(db),
            UserFindError::BinaryHex => crate::ctx::CtxError::Unsupported("api_find with a binary hex id"),
            UserFindError::RangeError(_) => crate::ctx::CtxError::Unsupported("api_find id past i64"),
        }
    }
}

/// `api_find(Account, raw)`'s id (`Ok(None)`: `RecordNotFound`).
pub async fn account_id(ctx: &crate::ctx::Ctx, raw: &str) -> Result<Option<i64>, Fallback> {
    match raw {
        "self" => return Ok(Some(ctx.domain_root_account.id)),
        "site_admin" => return Ok(Some(crate::site_admin::id(ctx).await?)),
        "default" => return Ok(Some(crate::site_admin::default_account(ctx).await?.id)),
        _ => {}
    }
    sis_table_id(ctx, SisTable::Accounts, raw).await
}

/// `api_find(Group, raw)`'s id (`Ok(None)`: `RecordNotFound`).
pub async fn group_id(ctx: &crate::ctx::Ctx, raw: &str) -> Result<Option<i64>, Fallback> {
    sis_table_id(ctx, SisTable::Groups, raw).await
}

async fn sis_table_id(ctx: &crate::ctx::Ctx, table: SisTable, raw: &str) -> Result<Option<i64>, Fallback> {
    mapped_id(ctx.app.db.default_pool(), ctx.domain_root_account.id, table, raw).await
}

pub async fn mapped_id(pool: &PgPool, root: i64, table: SisTable, raw: &str) -> Result<Option<i64>, Fallback> {
    if let Some(global) = global_id(raw) {
        return canvas_db::shards::relative_id(pool, global).await.map_err(db_err);
    }
    let (name, value) = match sis_key(raw)? {
        Some(SisKey::Id(id)) => return Ok(Some(id)),
        Some(SisKey::Column(n, v)) => (n, v),
        None => return Ok(None),
    };
    let ids = sis_id_by(pool, table, &name, &value, root).await.map_err(db_err)?;
    Ok(ids.and_then(first))
}

/// Resolve an enrollment term in the requested account. Rails expands
/// default/current on the domain root before applying the collection scope.
pub async fn enrollment_term_id(
    ctx: &crate::ctx::Ctx,
    root: i64,
    raw: &str,
    can_read_sis: bool,
) -> Result<Option<i64>, Fallback> {
    use canvas_db::enrollments_store as terms;
    let pool = ctx.app.db.default_pool();
    if let Some(global) = global_id(raw) {
        return canvas_db::shards::relative_id(pool, global).await.map_err(db_err);
    }
    if matches!(raw, "default" | "current") {
        if root != ctx.domain_root_account.id {
            return Ok(None);
        }
        if raw == "default" {
            return terms::ensure_default_term_id(pool, root, ctx.clock.now_naive()).await.map(Some).map_err(db_err);
        }
        let now = ctx.clock.now_naive();
        let terms = terms::list_terms(pool, root, Some(&["active".into()]), None).await.map_err(db_err)?;
        let mut current = terms.iter().filter(|term| {
            (term.start_at.is_some() || term.end_at.is_some())
                && term.start_at.is_none_or(|start| start <= now.into())
                && term.end_at.is_none_or(|end| end >= now.into())
        });
        return Ok(match (current.next(), current.next()) {
            (Some(term), None) => Some(term.id),
            _ => None,
        });
    }
    enrollment_term_lookup(pool, root, raw, can_read_sis).await
}

/// Report jobs have an account and pool but no HTTP request context.
pub async fn enrollment_term_lookup(
    pool: &PgPool,
    root: i64,
    raw: &str,
    can_read_sis: bool,
) -> Result<Option<i64>, Fallback> {
    use canvas_db::enrollments_store as terms;
    match sis_parse_id(raw) {
        Parsed::Id(id) => Ok(id),
        Parsed::Nothing => Ok(None),
        Parsed::Binary => Err(binary_hex_error()),
        Parsed::Overflow(v) => Err(range_error(&v)),
        Parsed::Column(name, value) if can_read_sis => match name.as_str() {
            "sis_term_id" => canvas_db::accounts_rows::find_enrollment_term_by_sis(pool, root, &value).await.map_err(db_err),
            "sis_integration_id" => Ok(terms::list_terms(pool, root, None, None).await.map_err(db_err)?
                .into_iter().filter(|term| term.integration_id.as_deref() == Some(&value))
                .map(|term| term.id).min()),
            _ => Ok(None),
        },
        Parsed::Column(..) => Ok(None),
    }
}

/// An `ID_REGEX` id past the shard width (`sis_parse_id` reads it as an id;
/// Switchman then finds its shard). Resolve it with `canvas_db::shards::relative_id`.
pub fn global_id(raw: &str) -> Option<i64> {
    let id = ruby_strip(raw);
    if id.is_empty() || id.len() > 19 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    id.parse::<i64>().ok().filter(|n| *n >= IDS_PER_SHARD)
}

/// `api_find(CourseSection, raw)`. Decode hex IDs before choosing the
/// indexed column and retain the domain root scope on both SIS forms.
pub async fn section_id(ctx: &crate::ctx::Ctx, raw: &str) -> Result<Option<i64>, Fallback> {
    if let Some(global) = global_id(raw) {
        return canvas_db::shards::relative_id(ctx.app.db.default_pool(), global).await.map_err(db_err);
    }
    use canvas_db::enrollments_store as sections;
    let pool = ctx.app.db.default_pool();
    let root = ctx.domain_root_account.id;
    let row = match sis_key(raw)? {
        Some(SisKey::Id(id)) => return Ok(Some(id)),
        Some(SisKey::Column(n, v)) if n == "sis_section_id" => sections::section_by_sis(pool, root, &v).await?,
        Some(SisKey::Column(n, v)) if n == "sis_integration_id" => sections::section_by_integration(pool, root, &v).await?,
        _ => return Ok(None),
    };
    Ok(row.map(|s| s.id))
}

/// Numeric-only collections have no SIS mapping for a named column.
/// Rails skips unknown columns in `Api.sis_parse_ids`.
pub fn plain_id(raw: &str) -> Result<Option<i64>, Fallback> {
    match sis_parse_id(raw) {
        Parsed::Id(id) => Ok(id),
        Parsed::Column(..) => Ok(None),
        Parsed::Binary => Err(binary_hex_error()),
        Parsed::Overflow(v) => Err(range_error(&v)),
        Parsed::Nothing => Ok(None),
    }
}

/// `Model.find(raw)`'s id: Switchman's `integral_id_for`, which takes
/// `/\A-?\d+\Z/` or `/\A(\d+)~(-?\d+)\Z/` and nothing else (`"12abc"`, `" 12"`
/// and `"sis_course_id:x"` are all `RecordNotFound`). `Ok(None)` is the
/// `RecordNotFound` no query can avoid; an id on another shard comes back
/// whole and matches no row on a single shard, as in Rails. An id past i64
/// raises `ActiveModel::RangeError`.
pub fn find_id(raw: &str) -> Result<Option<i64>, Fallback> {
    integral_id(raw)
        .map(|id| id.filter(|n| *n > 0))
        .map_err(|v| range_error(&v))
}

/// Switchman resolves the shard of an association's numeric id before
/// ActiveModel serializes its bigint. If the shard id also overflows,
/// the nested Shard.lookup raises for that value first.
pub fn associated_id(raw: &str) -> Result<Option<i64>, Fallback> {
    let width = IDS_PER_SHARD.ilog10() as usize;
    let mut digits = raw.trim_start_matches('-');
    let mut value = raw;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return find_id(raw);
    }
    while digits.len() > width {
        digits = &digits[..digits.len() - width];
        if digits.parse::<i64>().is_ok() {
            break;
        }
        value = digits;
    }
    find_id(value)
}

/// `where(id: raw)`'s id (also `find_by(id: raw)` on a column that isn't
/// the primary key's cast path): [`find_id`]'s forms first, then
/// ActiveModel's integer cast, `raw.to_i` when it starts with optional
/// whitespace, a sign and a digit (`"12abc"` and `" 12"` are 12). Values
/// past i64 match no row. `None`: no row can match.
pub fn where_id(raw: &str) -> Option<i64> {
    if let Ok(Some(id)) = integral_id(raw) {
        return (id > 0).then_some(id);
    }
    if integral_id(raw).is_err() {
        return None;
    }
    let s = raw.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if !digits.starts_with(|c: char| c.is_ascii_digit()) || s.starts_with('-') {
        return None;
    }
    // `String#to_i`: digits, with single underscores between them
    let mut n: i64 = 0;
    let mut prev_digit = false;
    let b = digits.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c.is_ascii_digit() {
            n = n.checked_mul(10)?.checked_add(i64::from(c - b'0'))?;
            prev_digit = true;
        } else if c == b'_' && prev_digit && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            prev_digit = false;
        } else {
            break;
        }
    }
    (n > 0).then_some(n)
}

/// Switchman `Shard.relative_id_for(raw, ...)` on one shard, which is
/// `integral_id_for(raw)`: `None` when it can't read `raw` (`"abc"`,
/// `"12abc"`); any other id, even 0, negative or past i64, is `Some` (one past
/// i64 is [`NO_ROW`], since it matches no row either).
pub fn integral_id_for(raw: &str) -> Option<i64> {
    integral_id(raw).unwrap_or(Some(NO_ROW))
}

/// What `Api.sis_parse_id` reads in `raw`, for a caller that looks the key
/// up in its own collection: `Ok(None)` is the relation's `none` (no row).
pub enum SisKey {
    Id(i64),
    /// `[sis_column, value]`, as `"sis_section_id"` or `"uuid"`.
    Column(String, String),
}

/// [`SisKey`] of `raw`, raising as `api_find` does for a non-UTF-8 `hex:`
/// value or an id past i64.
pub fn sis_key(raw: &str) -> Result<Option<SisKey>, Fallback> {
    match sis_parse_id(raw) {
        Parsed::Id(id) => Ok(id.map(SisKey::Id)),
        Parsed::Column(n, v) => Ok(Some(SisKey::Column(n, v))),
        Parsed::Nothing => Ok(None),
        Parsed::Binary => Err(binary_hex_error()),
        Parsed::Overflow(v) => Err(range_error(&v)),
    }
}

/// The id a route-local id helper hands its callers when no row can match:
/// no table has a row with id 0.
pub const NO_ROW: i64 = 0;

/// [`NO_ROW`] when every way Rails reads an id finds no row for `raw`: `find`,
/// `where(id:)`, `api_find` (with its SIS, `uuid:` and `self` forms) and
/// `to_i`. A route-local helper whose callers read their ids in different ways
/// can then answer `"abc"` or `"-1"` exactly like a missing numeric id,
/// leaving only the forms the readings disagree on (`"12abc"`, `" 12"`,
/// `"0~12"`, SIS ids) to the caller or to Rails.
pub fn no_row(raw: &str) -> Option<i64> {
    let special = matches!(raw, "self" | "default" | "site_admin");
    let none = !special
        && matches!(find_id(raw), Ok(None))
        && where_id(raw).is_none()
        && matches!(sis_parse_id(raw), Parsed::Nothing | Parsed::Id(None));
    none.then_some(NO_ROW)
}

/// Switchman `integral_id_for` on a string (`\Z` allows one final newline).
fn integral_id(raw: &str) -> Result<Option<i64>, String> {
    let s = raw.strip_suffix('\n').unwrap_or(raw);
    let signed = |p: &str| {
        let d = p.strip_prefix('-').unwrap_or(p);
        !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())
    };
    match s.split_once('~') {
        None if signed(s) => s.parse::<i64>().map(Some).map_err(|_| s.to_string()),
        Some((shard, local)) if signed(shard) && !shard.starts_with('-') && signed(local) => {
            let local: i128 = local.parse().map_err(|_| s.to_string())?;
            if local.abs() > i128::from(IDS_PER_SHARD) {
                return Ok(None);
            }
            let shard: i128 = shard.parse().map_err(|_| s.to_string())?;
            let id = shard * i128::from(IDS_PER_SHARD) + local.abs();
            let id = if local < 0 { -id } else { id };
            i64::try_from(id).map(Some).map_err(|_| id.to_string())
        }
        _ => Ok(None),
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
        assert_eq!(sis_parse_id("9999999999999999999"), Parsed::Overflow("9999999999999999999".into()));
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

    /// The Rails probe of `Course.find` and `Course.where(id:)` on one shard.
    #[test]
    fn find_and_where_cast_like_rails() {
        for (raw, find, wh) in [
            ("1358", Some(1358), Some(1358)),
            (" 1358", None, Some(1358)),
            ("\t1358", None, Some(1358)),
            ("1358 ", None, Some(1358)),
            ("1358abc", None, Some(1358)),
            ("1358.7", None, Some(1358)),
            ("+1358", None, Some(1358)),
            ("1_358", None, Some(1358)),
            ("-1358", None, None),
            ("abc", None, None),
            ("", None, None),
            ("0~1358", Some(1358), Some(1358)),
            ("0~1358\n", Some(1358), Some(1358)),
            ("1358\n", Some(1358), Some(1358)),
            ("1358\n\n", None, Some(1358)),
            ("1~1358", Some(10000000001358), Some(10000000001358)),
            ("0~-1358", None, None),
            ("0~10000000000001", None, None),
            (" 0~1358", None, None),
            ("0~1358 ", None, None),
            ("0~1358abc", None, None),
            ("1358~", None, Some(1358)),
            ("~1358", None, None),
            ("001358", Some(1358), Some(1358)),
            ("1e1", None, Some(1)),
            ("sis_course_id:x", None, None),
            ("99999999999999999999", None, None),
        ] {
            assert_eq!(find_id(raw).ok().flatten(), find, "find {raw:?}");
            assert_eq!(where_id(raw), wh, "where {raw:?}");
        }
        assert!(find_id("9999999999999999999").is_err());
        for raw in ["abc", "-1", "", "~5", "sis_course_id:", "uuid:short"] {
            assert_eq!(no_row(raw), Some(NO_ROW), "{raw:?}");
        }
        for raw in ["5", "0~5", "5abc", " 5", "+5", "self", "default", "sis_course_id:x", "9999999999999999999"] {
            assert_eq!(no_row(raw), None, "{raw:?}");
        }
        assert!(find_id("1000000~1").is_err());
    }
}
