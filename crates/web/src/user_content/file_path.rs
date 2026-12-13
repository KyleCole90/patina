//! Path lookup shared by relative file downloads and deleted attachment links.
use canvas_db::files_store as fdb;

use crate::api::Fallback;
use crate::routes::users::user_list::casecmp;

fn percent_unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn matches_name(name: Option<&str>, target: &str) -> bool {
    let Some(name) = name else { return false };
    if casecmp(name, target) {
        return true;
    }
    let unescaped = percent_unescape(name);
    casecmp(&unescaped, target)
}

/// `Folder.find_attachment_in_context_with_path(context, path)`.
pub(crate) async fn find_attachment_in_context_with_path(
    pool: &canvas_db::PgPool,
    context_type: &str,
    context_id: i64,
    path: &str,
) -> Result<Option<i64>, Fallback> {
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    if parts.len() < 2 {
        return Ok(None);
    }
    let root_name = parts[0];
    let roots = fdb::root_folder_ids_by_name(pool, context_type, context_id, root_name).await?;
    for root_id in roots {
        if let Some(att_id) = find_in_folder(pool, root_id, &parts[1..]).await? {
            return Ok(Some(att_id));
        }
    }
    Ok(None)
}

fn find_in_folder<'a>(
    pool: &'a canvas_db::PgPool,
    folder_id: i64,
    components: &'a [&'a str],
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<i64>, Fallback>> + Send + 'a>>
{
    Box::pin(async move {
        if components.is_empty() {
            return Ok(None);
        }
        let head = components[0];
        let rest = &components[1..];
        if rest.is_empty() {
            let atts = fdb::visible_folder_attachment_ids(pool, folder_id).await?;
            if let Some((id, _, _)) = atts
                .iter()
                .find(|(_, dn, _)| matches_name(dn.as_deref(), head))
            {
                return Ok(Some(*id));
            }
            if let Some((id, _, _)) = atts
                .iter()
                .find(|(_, _, fn_)| matches_name(fn_.as_deref(), head))
            {
                return Ok(Some(*id));
            }
            return Ok(None);
        }
        let subs = fdb::sub_folder_ids_by_name(pool, folder_id, head).await?;
        for sub_id in subs {
            if let Some(att_id) = find_in_folder(pool, sub_id, rest).await? {
                return Ok(Some(att_id));
            }
        }
        Ok(None)
    })
}
