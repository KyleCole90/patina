//! `Lti::ResourceLinksController`: index, show, create, bulk_create,
//! update and destroy, behind `gates::resource_links`' before_actions.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::lti_gates_rows::{self as rows, LinkKey, NewLink, ResourceLinkRow};
use canvas_db::lti_rows::{CourseRow, ExternalToolRow};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::bookmark::{self, Bookmark};
use super::gates;
use super::tool_finder;
use super::{Env, Outcome};
use crate::AppState;
use crate::api::{self, Fallback, Param};

const MAX_BULK_CREATE: usize = 100;

fn course_param(p: &[(String, String)]) -> String {
    p.iter().find(|(k, _)| k == "course_id").map(|(_, v)| v.clone()).unwrap_or_default()
}

fn id_param(p: &[(String, String)]) -> String {
    p.iter().find(|(k, _)| k == "id").map(|(_, v)| v.clone()).unwrap_or_default()
}

macro_rules! handler {
    ($name:ident, $write:expr, $serve:path, |$e:ident, $course:ident, $id:ident, $path:ident| $body:expr) => {
        pub async fn $name(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
            let (raw, $id) = (course_param(&p), id_param(&p));
            let $path = req.uri().path().to_string();
            let json = gates::api_json(&req);
            $serve(app, req, move |call| async move {
                let ($e, $course) = gates::pass!(gates::course_checks(&call, json, &raw, $write).await?);
                let _ = (&$id, &$path);
                $body
            })
            .await
        }
    };
}

handler!(index, false, api::serve_json, |e, course, _id, path| {
    let base = format!("{}{}", e.call.origin, path);
    index_action(&e, &course, &base).await
});

handler!(show, false, api::serve_json, |e, course, id, _path| {
    let s = Scope::new(&e, &course, include_deleted(&e));
    let Some(link) = s.find(&id).await? else {
        return e.render(api::ApiError::NotFound);
    };
    let body = s.link_json(&link).await?;
    Ok(e.call.json(body))
});

handler!(create, true, api::serve_json, |e, course, _id, _path| create_action(&e, &course).await);

handler!(bulk_create, true, api::serve_json_any, |e, course, _id, _path| bulk_action(&e, &course).await);

handler!(update, true, api::serve_json, |e, course, id, _path| update_action(&e, &course, &id).await);

handler!(destroy, true, api::serve_json, |e, course, id, _path| {
    // `params.delete(:include_deleted)`
    let s = Scope::new(&e, &course, false);
    let Some(link) = s.find(&id).await? else {
        return e.render(api::ApiError::NotFound);
    };
    let (kind, item) = s.kind(&link).await?;
    if kind != "rich_content" {
        return Ok(render_error(
            &e,
            "invalid_resource_link",
            "Cannot delete resource links associated with Assignments, Module Items, or Collaborations",
        ));
    }
    let now = e.call.ctx.clock.now_naive();
    rows::delete_link(e.pool, link.id, now).await?;
    let link = ResourceLinkRow { workflow_state: "deleted".into(), updated_at: now, ..link };
    let body = link_json(&e, course.id, &link, kind, item).map_err(|_| Fallback::AFTER_WRITE)?;
    Ok(e.call.json(saved_order(body, &["workflow_state"])))
});

/// The key order after a save: AR rebuilds the attribute set with the
/// attributes written, then those validation read (the uniqueness check),
/// ahead of the rest.
fn saved_order(body: Value, written: &[&str]) -> Value {
    let Value::Object(mut m) = body else { return body };
    let mut out = Map::new();
    for k in written.iter().chain(&["workflow_state", "context_id", "context_type", "lookup_uuid"]) {
        if let Some(v) = m.shift_remove(*k) {
            out.insert((*k).to_string(), v);
        }
    }
    out.extend(m);
    Value::Object(out)
}

/// `params[:include_deleted]`: any value but `nil` counts.
fn include_deleted(e: &Env<'_>) -> bool {
    e.call.params.value("include_deleted").is_some_and(|v| !matches!(v, Param::Null))
}

/// `render_error(code, message)`: 422.
fn render_error(e: &Env<'_>, code: &str, message: &str) -> Response {
    e.call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, json!({"errors": [{"code": code, "message": message}]}))
}

/// The course and `base_scope`'s `include_deleted`, with the per-request
/// lookups `resource_link_type` memoizes.
struct Scope<'a, 'e> {
    e: &'a Env<'e>,
    course: &'a CourseRow,
    include_deleted: bool,
}

impl<'a, 'e> Scope<'a, 'e> {
    fn new(e: &'a Env<'e>, course: &'a CourseRow, include_deleted: bool) -> Self {
        Scope { e, course, include_deleted }
    }

    /// `#resource_link`: `lookup_uuid:`/`resource_link_uuid:` prefixes, else `find(id)`.
    async fn find(&self, raw: &str) -> Result<Option<ResourceLinkRow>, Fallback> {
        let raw = raw.strip_suffix(".json").unwrap_or(raw);
        // `include?` then `sub`: `lookup_uuid:` is checked first (matching Rails `if/elsif`)
        let key = if raw.contains("lookup_uuid:") {
            let u = raw.replacen("lookup_uuid:", "", 1);
            return Ok(match super::launches::canonical_uuid(&u) {
                Some(u) => rows::course_link(self.e.pool, self.course.id, self.include_deleted, &LinkKey::LookupUuid(&u)).await?,
                None => None,
            });
        } else if raw.contains("resource_link_uuid:") {
            let u = raw.replacen("resource_link_uuid:", "", 1);
            return Ok(match super::launches::canonical_uuid(&u) {
                Some(u) => rows::course_link(self.e.pool, self.course.id, self.include_deleted, &LinkKey::ResourceLinkUuid(&u)).await?,
                None => None,
            });
        } else {
            // `find(id)` casts the param as AR does: non-integer casts to 0 -> 404
            let id = crate::api::paginate::ruby_to_i(raw) as i64;
            if id <= 0 {
                return Ok(None);
            }
            LinkKey::Id(id)
        };
        Ok(rows::course_link(self.e.pool, self.course.id, self.include_deleted, &key).await?)
    }

    /// `resource_link_type(link)` and `link_id_to_module_item_id[link.id]`.
    async fn kind(&self, link: &ResourceLinkRow) -> Result<(&'static str, Option<i64>), Fallback> {
        let items = self.module_items().await?;
        let item = items.get(&link.id).copied();
        if link.context_type == "Assignment" {
            return Ok(("assignment", item));
        }
        if item.is_some() {
            return Ok(("module_item", item));
        }
        let collab = rows::collaboration_lookup_uuids(self.e.pool, self.course.id, self.include_deleted).await?;
        if collab.iter().any(|u| *u == link.lookup_uuid) {
            return Ok(("collaboration", item));
        }
        Ok(("rich_content", item))
    }

    async fn module_items(&self) -> Result<HashMap<i64, i64>, Fallback> {
        // `pluck(...).to_h`: a later tag wins
        Ok(rows::link_module_items(self.e.pool, self.course.id, self.include_deleted).await?.into_iter().collect())
    }

    async fn link_json(&self, link: &ResourceLinkRow) -> Result<Value, Fallback> {
        let (kind, item) = self.kind(link).await?;
        link_json(self.e, self.course.id, link, kind, item)
    }
}

/// `lti_resource_link_json(link, ..., type, content_tag_id)`: every column
/// (`api_json`), then `resource_type`, `canvas_launch_url` and the module item.
fn link_json(e: &Env<'_>, course: i64, l: &ResourceLinkRow, kind: &str, item: Option<i64>) -> Result<Value, Fallback> {
    let custom = match l.custom.as_deref() {
        None => Value::Null,
        Some(t) => serde_json::from_str(t).map_err(|err| Fallback::raised("JSON::ParserError", err.to_string()))?,
    };
    let t = |d: NaiveDateTime| Value::String(api::json::time(d.and_utc()));
    let mut m = Map::new();
    m.insert("id".into(), json!(l.id));
    m.insert("created_at".into(), t(l.created_at));
    m.insert("updated_at".into(), t(l.updated_at));
    m.insert("context_external_tool_id".into(), json!(l.context_external_tool_id));
    m.insert("workflow_state".into(), json!(l.workflow_state));
    m.insert("root_account_id".into(), json!(l.root_account_id));
    m.insert("context_id".into(), json!(l.context_id));
    m.insert("context_type".into(), json!(l.context_type));
    m.insert("custom".into(), custom);
    m.insert("lookup_uuid".into(), json!(l.lookup_uuid));
    m.insert("resource_link_uuid".into(), json!(l.resource_link_uuid));
    m.insert("url".into(), json!(l.url));
    m.insert("lti_1_1_id".into(), json!(l.lti_1_1_id));
    m.insert("title".into(), json!(l.title));
    m.insert("resource_type".into(), json!(kind));
    let origin = &e.call.origin;
    // IN_COURSE restricts the scope to this course and its own assignments.
    let launch = if kind == "assignment" {
        format!("{origin}/courses/{course}/assignments/{}", l.context_id)
    } else {
        format!("{origin}/courses/{course}/external_tools/retrieve?resource_link_lookup_uuid={}", l.lookup_uuid)
    };
    m.insert("canvas_launch_url".into(), json!(launch));
    if let Some(item) = item {
        m.insert("associated_content_type".into(), json!("ModuleItem"));
        m.insert("associated_content_id".into(), json!(item));
    }
    Ok(Value::Object(m))
}

async fn index_action(e: &Env<'_>, course: &CourseRow, base: &str) -> Outcome {
    let per_page = bookmark::per_page_for(&e.call.params, 50);
    // SimpleBookmarker validates strings with Time.parse, but preserves
    // the supplied token (including the original spelling) in the Link header.
    let (after, current) = match bookmark::page(&e.call.params)? {
        Bookmark::After(b) => match b.as_slice() {
            [Value::String(t), id] => {
                let time = bookmark::time(t).or_else(|| {
                    let utc = crate::routes::calendar::tz::CalTz::utc();
                    crate::time_parse::chrono_zone_parse(&utc, t, e.call.ctx.clock.now_naive()).ok().flatten()
                });
                let after = time.zip(bookmark::int(id));
                (after, after.map(|_| Value::Array(b)))
            }
            _ => (None, None),
        },
        Bookmark::First => (None, None),
    };
    let s = Scope::new(e, course, include_deleted(e));
    let mut links = rows::course_links_page(e.pool, course.id, s.include_deleted, after, per_page + 1).await?;
    let next = (links.len() as i64 > per_page).then(|| {
        links.truncate(per_page as usize);
        let last = links.last().expect("a full page");
        json!([bookmark::format_time(last.created_at), last.id])
    });
    let items = s.module_items().await?;
    let collab = rows::collaboration_lookup_uuids(e.pool, course.id, s.include_deleted).await?;
    let mut out = Vec::with_capacity(links.len());
    for l in &links {
        let item = items.get(&l.id).copied();
        let kind = if l.context_type == "Assignment" {
            "assignment"
        } else if item.is_some() {
            "module_item"
        } else if collab.iter().any(|u| *u == l.lookup_uuid) {
            "collaboration"
        } else {
            "rich_content"
        };
        out.push(link_json(e, course.id, l, kind, item)?);
    }
    let link = bookmark::link_header(&e.call.params, base, per_page, current.as_ref(), next.as_ref());
    Ok(api::with_link(e.call.json(Value::Array(out)), &link))
}

/// `valid_custom?`: absent, or a hash of string keys to string values.
fn valid_custom(v: Option<&Param>) -> bool {
    match v {
        None | Some(Param::Null) => true,
        Some(Param::Hash(h)) => h.values().all(|v| matches!(v, Param::Str(_))),
        Some(_) => false,
    }
}

/// `valid_url?`: `nil`, or a string that `URI.parse` takes. Non-strings are invalid.
fn valid_url(v: Option<&Param>) -> bool {
    match v {
        None | Some(Param::Null) => true,
        Some(Param::Str(s)) => ruby_uri_parses(s),
        Some(_) => false,
    }
}

/// URI.parse also accepts relative references and opaque URIs. Tool
/// matching is a separate check after syntax validation.
fn ruby_uri_parses(s: &str) -> bool {
    if s.trim() != s || !super::crypto::uri_parses(s) || s.matches('#').count() > 1 {
        return false;
    }
    let first = s.split(['/', '?', '#']).next().unwrap_or_default();
    let rest = if let Some((scheme, _)) = first.split_once(':') {
        if !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            return false;
        }
        &s[scheme.len() + 1..]
    } else {
        s
    };
    let Some(authority) = rest.strip_prefix("//") else {
        return !rest.split(['?', '#']).next().unwrap_or_default().contains(['[', ']']);
    };
    let authority = authority.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.split_once('@').map_or(authority, |(_, hp)| hp);
    let port = if let Some(ip) = host_port.strip_prefix('[') {
        let Some((ip, suffix)) = ip.split_once(']') else { return false };
        if ip.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        suffix
    } else {
        if host_port.contains(['[', ']', '@']) {
            return false;
        }
        &host_port[host_port.find(':').unwrap_or(host_port.len())..]
    };
    port.is_empty() || port.strip_prefix(':').is_some_and(|p| p.bytes().all(|c| c.is_ascii_digit()))
}

/// A permitted scalar param (`params.permit(:url, :title)`): a hash or list
/// is dropped (`None`), `nil` stays `None`, scalars coerce to string.
fn scalar(v: Option<&Param>) -> Option<String> {
    match v {
        None | Some(Param::Null) | Some(Param::Hash(_)) | Some(Param::List(_)) => None,
        Some(Param::Str(s)) | Some(Param::Num(s)) => Some(s.clone()),
        Some(Param::Bool(b)) => Some(if *b { "true".into() } else { "false".into() }),
    }
}

/// `custom` as stored (`validate_custom_params`, after `valid_custom?`).
fn custom_text(v: Option<&Param>) -> Option<String> {
    match v {
        Some(p @ Param::Hash(_)) => Some(p.to_json().to_string()),
        _ => None,
    }
}

/// `Lti::ToolFinder.from_url(url, course, only_1_3: true)`.
async fn tool_from_url(e: &Env<'_>, course: &CourseRow, url: Option<&str>) -> Result<Option<ExternalToolRow>, Fallback> {
    let Some(url) = url else {
        return Ok(None);
    };
    let contexts = tool_finder::course_contexts(e.pool, course.id, course.account_id).await?;
    let mut ranked = tool_finder::potential_matching_tools(e.pool, &contexts, false, None, None).await?;
    ranked.retain(|r| !matches!(r.tool.workflow_state.as_str(), "deleted" | "disabled") && r.tool.lti_version == "1.3");
    if e.account_flag(course.root_account_id, "lti_registrations_next").await? {
        let ids: Vec<i64> = canvas_db::lti_rows::account_chain(e.pool, course.account_id).await?.iter().map(|a| a.id).collect();
        let paths = super::lti_apps::context_control_paths(&ids, Some(course.id));
        let available = canvas_db::lti_rows::context_control_available_deployment_ids(e.pool, &paths).await?;
        ranked.retain(|r| available.contains(&r.tool.id));
    }
    Ok(tool_finder::first_matching_tool(url, &ranked))
}

async fn create_action(e: &Env<'_>, course: &CourseRow) -> Outcome {
    let p = &e.call.params;
    if !valid_custom(p.value("custom")) {
        return Ok(render_error(e, "invalid_custom", "'custom' param must contain key/value pairs"));
    }
    if !valid_url(p.value("url")) {
        return Ok(render_error(e, "invalid_url", "'url' param must be a valid URL"));
    }
    let url = scalar(p.value("url"));
    let title = scalar(p.value("title"));
    let Some(tool) = tool_from_url(e, course, url.as_deref()).await? else {
        return Ok(render_error(e, "invalid_url", "No tool found for the provided URL"));
    };
    let custom = custom_text(p.value("custom"));
    let now = e.call.ctx.clock.now_naive();
    let link = NewLink { tool_id: tool.id, root_account_id: tool.root_account_id, url: url.as_deref(), title: title.as_deref(), custom: custom.as_deref() };
    let ids = rows::insert_course_links(e.pool, course.id, &[link], now).await?;
    let made = rows::links_by_ids(e.pool, &ids).await.map_err(Fallback::after_write)?;
    let link = made.first().ok_or(Fallback::AFTER_WRITE)?;
    Ok(e.call.json(link_json(e, course.id, link, "rich_content", None).map_err(|_| Fallback::AFTER_WRITE)?))
}

async fn bulk_action(e: &Env<'_>, course: &CourseRow) -> Outcome {
    let items = match e.call.params.value("_json") {
        // Strong parameters drop non-hash entries before the size check.
        Some(Param::List(items)) => items.iter().filter_map(|v| match v {
            Param::Hash(h) => Some(h),
            _ => None,
        }).collect::<Vec<_>>(),
        // `permit` drops anything but a list, then `nil.size`
        None | Some(Param::Null | Param::Str(_) | Param::Num(_) | Param::Bool(_)) => {
            return Err(Fallback::nil_method("size"));
        }
        Some(v @ Param::Hash(_)) => return Err(Fallback::no_method_on("size", v)),
    };
    if items.len() > MAX_BULK_CREATE {
        return Ok(render_error(
            e,
            "invalid_request",
            &format!("Cannot create more than {MAX_BULK_CREATE} resource links at once"),
        ));
    }
    let mut possible = Vec::with_capacity(items.len());
    for h in items {
        // `permit(_json: [:url, :title, { custom: ANYTHING }])`
        let url = h.get("url").filter(|v| !matches!(v, Param::Hash(_) | Param::List(_)));
        let tool = match url {
            Some(Param::Str(u)) => tool_from_url(e, course, Some(u)).await?,
            _ => None,
        };
        possible.push((url, h.get("title"), h.get("custom"), tool));
    }
    let mut errors = Vec::new();
    for (url, _, custom, tool) in &possible {
        let url_value = url.map_or(Value::Null, Param::to_json);
        if !valid_url(*url) {
            errors.push(json!({"value": url_value, "error": "invalid_url", "message": "'url' param must be a valid URL"}));
        } else if !valid_custom(custom.filter(|c| !matches!(c, Param::Null))) {
            let v = custom.map_or(Value::Null, Param::to_json);
            errors.push(json!({"value": v, "error": "invalid_custom", "message": "'custom' param must contain key/value pairs"}));
        } else if tool.is_none() {
            errors.push(json!({"value": url_value, "error": "invalid_url", "message": "No tool found for the provided URL"}));
        }
    }
    if !errors.is_empty() {
        return Ok(e.call.enc.render(StatusCode::UNPROCESSABLE_ENTITY, json!({ "errors": errors })));
    }
    let mut owned = Vec::with_capacity(possible.len());
    for (url, title, custom, tool) in &possible {
        owned.push((scalar(*url), scalar(*title), custom_text(*custom), tool.as_ref().expect("checked").id));
    }
    let links: Vec<NewLink<'_>> = owned
        .iter()
        .map(|(url, title, custom, tool_id)| NewLink {
            tool_id: *tool_id,
            root_account_id: course.root_account_id,
            url: url.as_deref(),
            title: title.as_deref(),
            custom: custom.as_deref(),
        })
        .collect();
    let now = e.call.ctx.clock.now_naive();
    let ids = rows::insert_course_links(e.pool, course.id, &links, now).await?;
    // `where(id: ids)` without an order: Postgres returns them in id order here
    let made = rows::links_by_ids(e.pool, &ids).await.map_err(Fallback::after_write)?;
    let out: Result<Vec<Value>, Fallback> = made.iter().map(|l| link_json(e, course.id, l, "rich_content", None)).collect();
    Ok(e.call.json(Value::Array(out.map_err(|_| Fallback::AFTER_WRITE)?)))
}

async fn update_action(e: &Env<'_>, course: &CourseRow, raw_id: &str) -> Outcome {
    let p = &e.call.params;
    if !valid_custom(p.value("custom")) {
        return Ok(render_error(e, "invalid_custom", "'custom' param must contain key/value pairs"));
    }
    if !valid_url(p.value("url")) {
        return Ok(render_error(e, "invalid_url", "'url' param must be a valid URL"));
    }
    let s = Scope::new(e, course, include_deleted(e));
    let mut link: Option<ResourceLinkRow> = None;
    macro_rules! link {
        () => {{
            if link.is_none() {
                match s.find(raw_id).await? {
                    Some(l) => link = Some(l),
                    None => return e.render(api::ApiError::NotFound),
                }
            }
            link.as_ref().expect("loaded")
        }};
    }
    // `validate_tool`: `context_external_tool_id` null skips `validate_tool` and hits `RecordInvalid` on save
    let tool_param = p.value("context_external_tool_id");
    let tool_is_null = matches!(tool_param, Some(Param::Null));
    let new_tool = match tool_param {
        None | Some(Param::Null) => None,
        Some(v) => match v.text().map(crate::api::paginate::ruby_to_i) {
            Some(id) if id > 0 => canvas_db::lti_rows::find_external_tool(e.pool, id as i64).await?,
            _ => None,
        },
    };
    if tool_param.is_some() && !tool_is_null {
        let ok = match &new_tool {
            Some(t) => t.root_account_id == link!().root_account_id,
            None => false,
        };
        if !ok {
            return Ok(render_error(
                e,
                "context_external_tool_id",
                "'context_external_tool_id' param must be a valid ContextExternalTool ID",
            ));
        }
    }
    // `validate_url_match_tool`
    let url_param = p.value("url").filter(|v| !matches!(v, Param::Null));
    if url_param.is_some() || new_tool.is_some() {
        let url = match url_param {
            Some(v) => v.text().map(str::to_string),
            None => link!().url.clone(),
        };
        let tool = match &new_tool {
            Some(t) => t.clone(),
            None => {
                let id = link!().context_external_tool_id;
                canvas_db::lti_rows::find_external_tool(e.pool, id).await?.ok_or_else(|| Fallback::nil_method("matches_host?"))?
            }
        };
        if let Some(url) = url {
            if !super::settings::tool_matches_host(&tool, &url) {
                return Ok(render_error(
                    e,
                    "url_tool_mismatch",
                    "'url' param must match the tool associated with 'context_external_tool_id'",
                ));
            }
        }
    }
    let current = link!().clone();
    if tool_is_null {
        return Ok(super::ags_writes::record_invalid(&[("context_external_tool_id", ("can't be blank", "blank"))]));
    }
    // `update!(params.permit(:url, :context_external_tool_id, custom: ANYTHING))`
    let new_url_owned: Option<Option<String>> = match p.value("url") {
        None => None,
        Some(Param::Null) => Some(None),
        Some(v) => Some(scalar(Some(v))),
    };
    let new_url = new_url_owned.as_ref().map(|u| u.as_deref()).filter(|u| *u != current.url.as_deref());
    let tool_id = new_tool.as_ref().map(|t| t.id).filter(|id| *id != current.context_external_tool_id);
    let new_custom = match p.value("custom") {
        Some(c @ Param::Hash(_)) => {
            let v = c.to_json();
            let old: Option<Value> = current.custom.as_deref().and_then(|t| serde_json::from_str(t).ok());
            (old.as_ref() != Some(&v)).then(|| v.to_string())
        }
        _ => None,
    };
    let mut out = current;
    if new_url.is_some() || tool_id.is_some() || new_custom.is_some() {
        let now = e.call.ctx.clock.now_naive();
        rows::update_link(e.pool, out.id, new_url, tool_id, new_custom.as_deref().map(Some), now).await?;
        out = rows::links_by_ids(e.pool, &[out.id]).await.map_err(Fallback::after_write)?.pop().ok_or(Fallback::AFTER_WRITE)?;
    }
    let body = s.link_json(&out).await.map_err(|_| Fallback::AFTER_WRITE)?;
    // `update!` assigns the permitted params in filter order
    let written: Vec<&str> = ["url", "context_external_tool_id", "custom"].into_iter().filter(|k| p.value(k).is_some()).collect();
    Ok(e.call.json(saved_order(body, &written)))
}
