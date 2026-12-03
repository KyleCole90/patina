//! `Api.sis_parse_id` for the `api_find` callers that take SIS-style ids.

use canvas_core::id::GlobalId;
use canvas_db::api_find::{CourseColumn, UserColumn, course_id_by, user_id_by};
use canvas_db::PgPool;

use super::{Call, Fallback};

/// `api_find(Course, raw)` to a local course id: `Ok(None)` is the
/// `RecordNotFound` (also for an id like `-1` that matches no lookup). Handles numeric ids, `sis_course_id:`,
/// `sis_integration_id:`, `lti_context_id:`, their `hex:` forms and `uuid:`.
pub async fn course_id(call: &Call, raw: &str) -> Result<Option<i64>, Fallback> {
    course_id_in(&call.ctx, raw).await
}

/// [`course_id`] for a page handler, which has a `Ctx` but no `Call`.
pub async fn course_id_in(ctx: &crate::ctx::Ctx, raw: &str) -> Result<Option<i64>, Fallback> {
    let raw = raw.trim();
    if let Some(id) = GlobalId::parse(raw) {
        if id.shard() != 0 {
            return Err(Fallback("cross-shard id"));
        }
        return Ok(Some(id.0));
    }
    if raw.is_empty() || !raw.contains(':') {
        // `sis_parse_id` maps nothing: the lookup finds no row
        return Ok(None);
    }
    let (column, value) = if let Some(v) = raw.strip_prefix("uuid:") {
        if v.len() < 36 || !v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'|') {
            return Err(Fallback("api_find with a non-numeric id"));
        }
        (CourseColumn::Uuid, v.to_string())
    } else {
        let (hex, rest) = match raw.strip_prefix("hex:") {
            Some(r) => (true, r),
            None => (false, raw),
        };
        let Some((name, v)) = rest.split_once(':') else {
            return Err(Fallback("api_find with a non-numeric id"));
        };
        let column = match name {
            "sis_course_id" => CourseColumn::SisSourceId,
            "sis_integration_id" => CourseColumn::IntegrationId,
            "lti_context_id" => CourseColumn::LtiContextId,
            _ => return Err(Fallback("api_find with a non-numeric id")),
        };
        let value = if hex {
            decode_hex(v).ok_or(Fallback("api_find with a non-numeric id"))?
        } else if v.is_empty() {
            return Err(Fallback("api_find with a non-numeric id"));
        } else {
            v.to_string()
        };
        (column, value)
    };
    let pool = ctx.app.db.default_pool();
    let ids = course_id_by(pool, column, &value, ctx.domain_root_account.id).await?;
    match ids.as_slice() {
        [] => Ok(None),
        [id] => Ok(Some(*id)),
        _ => Err(Fallback("api_find with an ambiguous sis id")),
    }
}

/// `api_find(User, raw)` to a local user id, `Ok(None)` being the
/// `RecordNotFound`. `self` is `current_user` (none when logged out). Takes a
/// pool and root account rather than a `Call` so authentication can use it.
/// `Err` names the fallback reason.
pub async fn user_id(
    pool: &PgPool,
    root_account_id: i64,
    current_user: Option<i64>,
    raw: &str,
) -> Result<Option<i64>, UserFindError> {
    let raw = raw.trim();
    if raw == "self" {
        if let Some(id) = current_user {
            return Ok(Some(id));
        }
    }
    if let Some(id) = GlobalId::parse(raw) {
        if id.shard() != 0 {
            return Err(UserFindError::Unported("cross-shard id"));
        }
        return Ok(Some(id.0));
    }
    let (column, value) = if let Some(v) = raw.strip_prefix("uuid:") {
        if v.len() < 36 || !v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'|') {
            return Ok(None);
        }
        (UserColumn::Uuid, v.to_string())
    } else {
        let (hex, rest) = match raw.strip_prefix("hex:") {
            Some(r) => (true, r),
            None => (false, raw),
        };
        let Some((name, v)) = rest.split_once(':') else {
            return Ok(None);
        };
        if !(name.starts_with("sis_") || name.starts_with("lti_"))
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Ok(None);
        }
        let column = match name {
            "sis_user_id" => UserColumn::SisUserId,
            "sis_login_id" => UserColumn::SisLoginId,
            "sis_integration_id" => UserColumn::SisIntegrationId,
            "lti_context_id" | "lti_1_1_id" => UserColumn::LtiContextId,
            "lti_1_3_id" => UserColumn::LtiId,
            "lti_user_id" => return Err(UserFindError::Unported("api_find user by lti_user_id")),
            _ => return Ok(None),
        };
        let value = if hex {
            match decode_hex(v) {
                Some(v) => v,
                // `hex:` that isn't hex is read as a plain column named `hex:...`
                None => return Ok(None),
            }
        } else if v.is_empty() {
            return Ok(None);
        } else {
            v.to_string()
        };
        (column, value)
    };
    let ids = user_id_by(pool, column, &value, root_account_id).await.map_err(UserFindError::Db)?;
    match ids.as_slice() {
        [] => Ok(None),
        [id] => Ok(Some(*id)),
        // Rails takes `.first` of an unordered relation
        _ => Err(UserFindError::Unported("api_find with an ambiguous sis id")),
    }
}

#[derive(Debug)]
pub enum UserFindError {
    Db(canvas_db::Error),
    Unported(&'static str),
}

impl From<UserFindError> for Fallback {
    fn from(e: UserFindError) -> Self {
        match e {
            UserFindError::Db(_) => Fallback("api_find database error"),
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

/// `[hex].pack("H*")`, for an even run of hex digits that decodes to UTF-8.
fn decode_hex(v: &str) -> Option<String> {
    if v.is_empty() || v.len() % 2 != 0 {
        return None;
    }
    let bytes = (0..v.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(v.get(i..i + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

/// `api_find(Account or Group, raw)`'s id when no SIS lookup applies: a
/// numeric id, or `Ok(None)` for the `RecordNotFound` of a string
/// `sis_parse_id` maps to nothing. SIS-style ids (`sis_account_id:`) and
/// other shards go to Rails.
pub fn plain_id(raw: &str) -> Result<Option<i64>, Fallback> {
    let raw = raw.trim();
    if let Some(id) = GlobalId::parse(raw) {
        if id.shard() != 0 {
            return Err(Fallback("cross-shard id"));
        }
        return Ok(Some(id.0));
    }
    if raw.contains(':') {
        return Err(Fallback("api_find with a sis id"));
    }
    Ok(None)
}
