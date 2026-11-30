//! `Api.sis_parse_id` for the `api_find` callers that take SIS-style ids.

use canvas_core::id::GlobalId;
use canvas_db::api_find::{CourseColumn, course_id_by};

use super::{Call, Fallback};

/// `api_find(Course, raw)` to a local course id: `Ok(None)` is the
/// `RecordNotFound` (also for an id like `-1` that matches no lookup). Handles numeric ids, `sis_course_id:`,
/// `sis_integration_id:`, `lti_context_id:`, their `hex:` forms and `uuid:`.
pub async fn course_id(call: &Call, raw: &str) -> Result<Option<i64>, Fallback> {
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
    let pool = call.ctx.app.db.default_pool();
    let ids = course_id_by(pool, column, &value, call.ctx.domain_root_account.id).await?;
    match ids.as_slice() {
        [] => Ok(None),
        [id] => Ok(Some(*id)),
        _ => Err(Fallback("api_find with an ambiguous sis id")),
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
