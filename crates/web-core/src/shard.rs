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
}

fn collect_param(name: &str, value: &Param, ids: &mut Vec<i64>) {
    match value {
        Param::Hash(map) => {
            for (key, item) in map {
                collect_param(key, item, ids);
            }
        }
        Param::List(list) => {
            for item in list {
                collect_param(name, item, ids);
            }
        }
        Param::Str(s) | Param::Num(s)
            if matches!(
                name,
                "id" | "ids"
                    | "recipients"
                    | "context_code"
                    | "context_codes"
                    | "filter"
                    | "asset_string"
                    | "asset_strings"
                    | "scope"
            ) || name.ends_with("_id")
                || name.ends_with("_ids") =>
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
    if let Some(login) = login {
        for id in [Some(login.user.id), login.real.as_ref().map(|r| r.user.id)].into_iter().flatten() {
            let shard = GlobalId(id).shard();
            if shard > 0 {
                ids.push(shard);
            }
        }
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
            collect_param(key, value, &mut ids);
        }
    } else if let Some(query) = uri.query() {
        for (key, value) in Params::from_query(query).entries() {
            collect_param(key, value, &mut ids);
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
            "filter[account_ids][]=126%7E4&filter[account_ids][]=1270000000000012&context_codes[]=course_1290000000000001&recipients[]=course_130~5_students&body=1280000000000012",
        );
        let mut ids = Vec::new();
        for (key, value) in params.entries() {
            collect_param(key, value, &mut ids);
        }
        assert_eq!(ids, [126, 127, 129, 130]);
    }
}
