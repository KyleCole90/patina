//! Select Switchman schemas after authenticating on the domain shard.
//! Only decoded IDs select shards. A number embedded in free text or a
//! session credential must not change what a collection query sees.

use axum::http::Uri;
use canvas_core::id::GlobalId;

use crate::AppState;
use crate::api::{Param, Params};

/// Switchman uses S~L for foreign to_param values in generated paths.
pub fn to_param(id: i64) -> String {
    let gid = GlobalId(id);
    if gid.shard() == 0 {
        id.to_string()
    } else {
        format!("{}~{}", gid.shard(), gid.local())
    }
}

fn collect_id(raw: &str, ids: &mut Vec<i64>) {
    let trimmed = raw.trim().trim_end_matches(".json");
    if let Some(gid) = GlobalId::parse(trimmed)
        && gid.shard() > 0
    {
        ids.push(gid.shard());
        return;
    }
    for prefix in [
        "course_",
        "user_",
        "group_",
        "section_",
        "account_",
        "assignment_",
        "quiz_",
        "discussion_",
        "announcement_",
        "folder_",
        "attachment_",
        "calendar_event_",
        "appointment_group_",
        "context_module_",
        "wiki_page_",
        "learning_outcome_",
        "learning_outcome_group_",
        "rubric_",
        "rubric_association_",
        "collaboration_",
        "group_category_",
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let token = rest.split('_').next().unwrap_or(rest);
            if let Some(gid) = GlobalId::parse(token)
                && gid.shard() > 0
            {
                ids.push(gid.shard());
            }
            return;
        }
    }
    // Relay Global IDs (base64("TypeName-20000000000001") or "TypeName-2~1").
    if trimmed.len() >= 8 && trimmed.len() <= 96 && trimmed.is_ascii() {
        use base64::Engine as _;
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD
            .decode(trimmed)
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(trimmed))
            && let Ok(decoded) = std::str::from_utf8(&bytes)
            && let Some((_, tail)) = decoded.split_once('-')
            && let Some(gid) = GlobalId::parse(tail)
            && gid.shard() > 0
        {
            ids.push(gid.shard());
        }
    }
}

fn collect_graphql_query_ids(query: &str, ids: &mut Vec<i64>) {
    // Extract quoted or numeric ID literals following GraphQL `*Id:` / `id:` / `*Ids:` / `ids:` input keys.
    let bytes = query.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b':' {
            let mut k = i;
            while k > 0 && bytes[k - 1].is_ascii_whitespace() {
                k -= 1;
            }
            let key_end = k;
            while k > 0 && (bytes[k - 1].is_ascii_alphanumeric() || bytes[k - 1] == b'_') {
                k -= 1;
            }
            let key = &query[k..key_end];
            let is_id_key = matches!(key, "id" | "ids" | "contextCode" | "contextCodes")
                || key.ends_with("Id")
                || key.ends_with("Ids")
                || key.ends_with("_id")
                || key.ends_with("_ids");
            if is_id_key {
                let mut v = i + 1;
                while v < bytes.len() && bytes[v].is_ascii_whitespace() {
                    v += 1;
                }
                if v < bytes.len() && bytes[v] == b'[' {
                    v += 1;
                    while v < bytes.len() && bytes[v] != b']' {
                        while v < bytes.len() && (bytes[v].is_ascii_whitespace() || bytes[v] == b',') {
                            v += 1;
                        }
                        if v < bytes.len() && bytes[v] == b'"' {
                            v += 1;
                            let start = v;
                            while v < bytes.len() && bytes[v] != b'"' {
                                v += 1;
                            }
                            collect_id(&query[start..v], ids);
                            if v < bytes.len() {
                                v += 1;
                            }
                        } else if v < bytes.len() && (bytes[v].is_ascii_digit() || bytes[v] == b'~') {
                            let start = v;
                            while v < bytes.len() && (bytes[v].is_ascii_digit() || bytes[v] == b'~') {
                                v += 1;
                            }
                            collect_id(&query[start..v], ids);
                        } else {
                            break;
                        }
                    }
                } else if v < bytes.len() && bytes[v] == b'"' {
                    v += 1;
                    let start = v;
                    while v < bytes.len() && bytes[v] != b'"' {
                        v += 1;
                    }
                    collect_id(&query[start..v], ids);
                } else if v < bytes.len() && bytes[v].is_ascii_digit() {
                    let start = v;
                    while v < bytes.len() && (bytes[v].is_ascii_digit() || bytes[v] == b'~') {
                        v += 1;
                    }
                    collect_id(&query[start..v], ids);
                }
            }
        }
        i += 1;
    }
}

fn collect_param(name: &str, value: &Param, ids: &mut Vec<i64>, is_graphql: bool) {
    match value {
        Param::Hash(map) => {
            for (key, item) in map {
                collect_param(key, item, ids, is_graphql);
            }
        }
        Param::List(list) => {
            for item in list {
                collect_param(name, item, ids, is_graphql);
            }
        }
        Param::Str(s) if is_graphql && name == "query" => {
            collect_graphql_query_ids(s, ids);
        }
        Param::Str(s) if is_graphql && name == "variables" => {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(s) {
                let p = Param::from_json(val);
                collect_param("variables", &p, ids, true);
            }
        }
        Param::Str(s) | Param::Num(s)
            if matches!(
                name,
                "id" | "ids"
                    | "recipients"
                    | "context"
                    | "exclude"
                    | "context_code"
                    | "context_codes"
                    | "contextCode"
                    | "contextCodes"
                    | "filter"
                    | "asset_string"
                    | "asset_strings"
                    | "scope"
            ) || name.ends_with("_id")
                || name.ends_with("_ids")
                || name.ends_with("Id")
                || name.ends_with("Ids") =>
        {
            for part in s.split(',') {
                collect_id(part, ids);
            }
        }
        _ => {}
    }
}

pub async fn for_request(
    app: &AppState,
    uri: &Uri,
    params: Option<&Params>,
) -> Result<AppState, canvas_db::Error> {
    for_principals(app, uri, params, None).await
}

pub(crate) async fn for_principals(
    app: &AppState,
    uri: &Uri,
    params: Option<&Params>,
    login: Option<&crate::auth::Login>,
) -> Result<AppState, canvas_db::Error> {
    let mut ids = Vec::new();
    let is_graphql = uri.path().ends_with("/graphql");
    if let Some(login) = login {
        for id in [Some(login.user.id), login.real.as_ref().map(|r| r.user.id)].into_iter().flatten() {
            let shard = GlobalId(id).shard();
            if shard > 0 {
                ids.push(shard);
            }
        }
    }
    // `user.all_conversations` reaches conversations on other shards by
    // global id: inbox lists read them through those shards' views.
    if let Some(login) = login
        && matches!(uri.path(), "/api/v1/conversations" | "/conversations")
    {
        ids.extend(canvas_db::inbox_store::conversation_shards(app.db.default_pool(), login.user.id).await?);
    }
    for segment in uri.path().split('/') {
        if segment.contains('%') {
            if let Some(decoded) = canvas_core::cookie::rack_unescape(segment) {
                collect_id(&decoded, &mut ids);
            }
        } else {
            collect_id(segment, &mut ids);
        }
    }
    if let Some(params) = params {
        for (key, value) in params.entries() {
            collect_param(key, value, &mut ids, is_graphql);
        }
    } else if let Some(query) = uri.query() {
        for (key, value) in Params::from_query(query).entries() {
            collect_param(key, value, &mut ids, is_graphql);
        }
    }
    let Some(db) = app.db.including(&ids).await? else {
        return Ok(app.clone());
    };
    Ok(AppState::new(crate::App {
        db,
        ..(**app).clone()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_ids_select_shards_but_free_text_does_not() {
        let params = Params::from_query(
            "filter[account_ids][]=126%7E4&filter[account_ids][]=1270000000000012&context_codes[]=course_1290000000000001&recipients[]=course_130~5_students&context=group_1310000000000001&body=1280000000000012",
        );
        let mut ids = Vec::new();
        for (key, value) in params.entries() {
            collect_param(key, value, &mut ids, false);
        }
        assert_eq!(ids, [126, 127, 129, 130, 131]);
    }

    #[test]
    fn graphql_camel_case_relay_and_inline_ids_select_shards() {
        let relay = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "Course-1310000000000001");
        let mut ids = Vec::new();
        collect_param("courseId", &Param::Str("1320000000000001".into()), &mut ids, true);
        collect_param("id", &Param::Str(relay), &mut ids, true);
        collect_param(
            "query",
            &Param::Str(r#"mutation { createModule(input: {courseId: "1330000000000001", name: "9990000000000001"}) { module { _id } } }"#.into()),
            &mut ids,
            true,
        );
        assert_eq!(ids, [132, 131, 133]);
    }
}
