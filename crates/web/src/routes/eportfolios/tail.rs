//! Additional `EportfoliosController` and `EportfolioEntriesController` routes:
//! - `POST /eportfolios/{eportfolio_id}/reorder_categories`
//! - `POST /eportfolios/{eportfolio_id}/{eportfolio_category_id}/reorder_entries`
//! - `GET  /feeds/eportfolios/{eportfolio_id}.{format}` (`public_feed` Atom XML)
//! - `GET  /eportfolios/{eportfolio_id}/entries/{entry_id}/files/{attachment_id}` (`attachment`)

use std::collections::HashMap;
use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::eportfolios as store;
use serde_json::json;

use super::{Env, Outcome, apply_cache_buster, is_xhr};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::grading_content::serve_web;

// ---------------------------------------------------------------------------
// 1. `POST /eportfolios/{eportfolio_id}/reorder_categories`
// ---------------------------------------------------------------------------

pub(super) async fn reorder_categories(
    State(app): State<AppState>,
    Path(eportfolio_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    serve_web(app, req, true, move |call| async move {
        let e = Env::new(&call, false, xhr).await?;
        let id = e.local_id(&eportfolio_id)?;
        let Some(ep) = store::find_active_eportfolio(e.pool, id).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        let facts = e.load_facts(&[ep.user_id]).await?;
        if !e.ep_grants(&facts, &ep, "update").await? {
            return Ok(e.unauthorized());
        }
        let raw_order = match call.params.value("order") {
            None | Some(api::Param::Null) => return Err(Fallback::nil_method("split")),
            Some(other) => call.params.get("order").ok_or_else(|| {
                Fallback::raised(
                    "NoMethodError",
                    format!("undefined method 'split' for {}", api::raised::receiver(other)),
                )
            })?,
        };

        let mut ids = Vec::new();
        for part in raw_order.split(',') {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            ids.push(e.local_id(p)?);
        }
        let rows = store::reorder_categories(e.pool, ep.id, &ids, e.now()).await?;
        // Rails `@portfolio.eportfolio_categories.build.update_order(order)` appends an unsaved record `(nil, nil)`
        let mut pairs: Vec<serde_json::Value> = rows
            .into_iter()
            .map(|(cid, pos)| json!([cid, pos as i64]))
            .collect();
        pairs.push(json!([serde_json::Value::Null, serde_json::Value::Null]));
        Ok(call.json(serde_json::Value::Array(pairs)))
    })
    .await
}

// ---------------------------------------------------------------------------
// 2. `POST /eportfolios/{eportfolio_id}/{eportfolio_category_id}/reorder_entries`
// ---------------------------------------------------------------------------

pub(super) async fn reorder_entries(
    State(app): State<AppState>,
    Path((eportfolio_id, category_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    serve_web(app, req, true, move |call| async move {
        let e = Env::new(&call, false, xhr).await?;
        let ep_id = e.local_id(&eportfolio_id)?;
        let cat_id = e.local_id(&category_id)?;
        let Some(ep) = store::find_active_eportfolio(e.pool, ep_id).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        let facts = e.load_facts(&[ep.user_id]).await?;
        if !e.ep_grants(&facts, &ep, "update").await? {
            return Ok(e.unauthorized());
        }
        if store::find_category(e.pool, ep.id, cat_id).await?.is_none() {
            return Err(Fallback::NOT_FOUND);
        }
        let raw_order = match call.params.value("order") {
            None | Some(api::Param::Null) => return Err(Fallback::nil_method("split")),
            Some(other) => call.params.get("order").ok_or_else(|| {
                Fallback::raised(
                    "NoMethodError",
                    format!("undefined method 'split' for {}", api::raised::receiver(other)),
                )
            })?,
        };

        let mut ids = Vec::new();
        for part in raw_order.split(',') {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            ids.push(e.local_id(p)?);
        }
        let rows = store::reorder_entries(e.pool, ep.id, cat_id, &ids, e.now()).await?;
        let pairs: Vec<[i64; 2]> = rows.into_iter().map(|(eid, pos)| [eid, pos as i64]).collect();
        Ok(call.json(json!(pairs)))
    })
    .await
}

// ---------------------------------------------------------------------------
// 3. `GET /feeds/eportfolios/{eportfolio_id}.{format}` (`public_feed`)
// ---------------------------------------------------------------------------

pub(super) async fn public_feed(
    State(app): State<AppState>,
    Path(raw): Path<String>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    api::serve(app, req, move |call| public_feed_action(call, raw, xhr)).await
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

async fn public_feed_action(call: Call, raw: String, xhr: bool) -> Outcome {
    // `eportfolios/:eportfolio_id.:format`: the format is required
    let (id_str, atom) = match crate::api::format::split(&raw)? {
        (_, crate::api::format::Format::None) => return Err(Fallback::NO_ROUTE),
        (id, fmt) => (id, fmt == crate::api::format::Format::Other("atom")),
    };
    let e = Env::new(&call, false, xhr).await?;
    let ep_id = e.local_id(id_str)?;
    let Some(ep) = store::find_active_eportfolio(e.pool, ep_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let verifier_ok = call.params.get("verifier").is_some()
        && call.params.get("verifier") == ep.uuid.as_deref();
    if !ep.public.unwrap_or(false) && !verifier_ok {
        // `authorized_action(nil, nil, :bad_permission)` calls `nil.grants_any_right?`
        return Err(Fallback::nil_method("grants_any_right?"));
    }
    // `respond_to { format.atom }`
    if !atom {
        return Err(Fallback::UNKNOWN_FORMAT);
    }

    let cats = store::list_categories(e.pool, ep.id).await?;
    let cat_slugs: HashMap<i64, String> = cats
        .into_iter()
        .map(|c| (c.id, c.slug.unwrap_or_default()))
        .collect();
    let mut entries = store::list_entries_for_eportfolio(e.pool, ep.id).await?;
    entries.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| a.id.cmp(&b.id)));

    let host = call
        .ctx
        .test_host
        .as_deref()
        .unwrap_or("localhost");
    let link = format!("{}/eportfolios/{}", call.origin, ep.id);
    let title = format!("{} Feed", ep.name.as_deref().unwrap_or(""));
    let updated = entries
        .first()
        .map(|en| en.updated_at)
        .unwrap_or_else(|| e.now());
    let updated_iso = api::json::time(updated.and_utc());

    let mut xml = String::new();
    let _ = writeln!(xml, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        xml,
        "<feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">"
    );
    let _ = writeln!(xml, "  <author>");
    let _ = writeln!(xml, "    <name>canvas-lms</name>");
    let _ = writeln!(xml, "  </author>");
    let _ = writeln!(xml, "  <id>{}</id>", xml_escape(&link));
    let _ = writeln!(xml, "  <link href=\"{}\" rel=\"self\"/>", xml_escape(&link));
    let _ = writeln!(xml, "  <title>{}</title>", xml_escape(&title));
    let _ = writeln!(xml, "  <updated>{updated_iso}</updated>");

    for entry in &entries {
        let cat_slug = cat_slugs
            .get(&entry.eportfolio_category_id)
            .map(String::as_str)
            .unwrap_or("");
        let ent_slug = entry.slug.as_deref().unwrap_or("");
        let mut entry_url = format!("http://{host}/eportfolios/{}/{cat_slug}/{ent_slug}", ep.id);
        if verifier_ok {
            if let Some(ref u) = ep.uuid {
                entry_url.push_str(&format!("?verifier={u}"));
            }
        }
        let created_date = entry.created_at.format("%Y-%m-%d");
        let created_stamp = entry.created_at.format("%Y-%m-%d-%H-%M");
        let entry_id = format!(
            "tag:{host},{created_date}:/eportfoli_entries/eportfolio_entry_{}_{created_stamp}",
            entry.id
        );
        let pub_iso = api::json::time(entry.created_at.and_utc());
        let upd_iso = api::json::time(entry.updated_at.and_utc());

        let _ = writeln!(xml, "  <entry>");
        let _ = writeln!(xml, "    <author>");
        let _ = writeln!(xml, "      <name>ePortfolio Entry</name>");
        let _ = writeln!(xml, "    </author>");
        let _ = writeln!(xml, "    <content type=\"html\">Click to view page content</content>");
        let _ = writeln!(xml, "    <id>{}</id>", xml_escape(&entry_id));
        let _ = writeln!(xml, "    <link href=\"{}\"/>", xml_escape(&entry_url));
        let _ = writeln!(xml, "    <published>{pub_iso}</published>");
        let _ = writeln!(xml, "    <title>{}</title>", xml_escape(entry.name.as_deref().unwrap_or("")));
        let _ = writeln!(xml, "    <updated>{upd_iso}</updated>");
        let _ = writeln!(xml, "    <dc:date>{upd_iso}</dc:date>");
        let _ = writeln!(xml, "  </entry>");
    }
    let _ = writeln!(xml, "  <dc:date>{updated_iso}</dc:date>");
    let _ = writeln!(xml, "</feed>");

    let mut res = Response::new(axum::body::Body::from(xml));
    *res.status_mut() = StatusCode::OK;
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/atom+xml; charset=utf-8"),
    );
    Ok(apply_cache_buster(res, xhr, false))
}

// ---------------------------------------------------------------------------
// 4. `GET /eportfolios/{eportfolio_id}/entries/{entry_id}/files/{attachment_id}`
// ---------------------------------------------------------------------------

pub(super) async fn entry_attachment(
    State(app): State<AppState>,
    Path((eportfolio_id, entry_id, attachment_uuid)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    let headers = req.headers().clone();
    let uri = req.uri().clone();
    api::serve(app, req, move |call| {
        entry_attachment_action(call, eportfolio_id, entry_id, attachment_uuid, xhr, headers, uri)
    })
    .await
}

async fn entry_attachment_action(
    call: Call,
    raw_ep: String,
    raw_entry: String,
    att_uuid: String,
    xhr: bool,
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
) -> Outcome {
    // `before_action :require_user`
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let mut e = Env::new(&call, false, xhr).await?;
    let ep_id = e.local_id(&raw_ep)?;
    let entry_id = e.local_id(&raw_entry)?;
    let Some(ep) = store::find_active_eportfolio(e.pool, ep_id).await? else {
        if xhr {
            return Err(Fallback::NOT_FOUND);
        }
        let req = super::page_req_from_call(&call, &headers, &uri, true);
        return super::not_found_after_rce(&req, &headers, true).await;
    };
    e.session_ep_ids = Some(super::session_eportfolio_ids(&call)?.1);
    let facts = e.load_facts(&[ep.user_id]).await?;
    if !e.ep_grants(&facts, &ep, "read").await? {
        if !xhr {
            let req = super::page_req_from_call(&call, &headers, &uri, true);
            return super::unauthorized_after_rce(&req, &headers, true).await;
        }
        let at = crate::page::error_pages::ErrorAt { no_context: true, ..Default::default() };
        return Err(Fallback::unauthorized_at(at));
    }
    if store::find_entry(e.pool, ep.id, entry_id).await?.is_none() {
        if xhr {
            return Err(Fallback::NOT_FOUND);
        }
        let req = super::page_req_from_call(&call, &headers, &uri, true);
        return super::not_found_after_rce(&req, &headers, true).await;
    }
    let files = store::user_attachments(e.pool, ep.user_id).await?;
    let Some(att) = files.into_iter().find(|f| f.1.as_deref() == Some(att_uuid.as_str())) else {
        let res = call.error(ApiError::Json(
            StatusCode::NOT_FOUND,
            json!({ "message": "Not Found" }),
        ));
        return Ok(apply_cache_buster(res, xhr, false));
    };
    let verifier = att.1.as_deref().unwrap_or("");
    let loc = format!("{}/files/{}/download?verifier={verifier}", call.origin, att.0);
    Ok(apply_cache_buster(crate::redirect::found(&loc), xhr, false))
}
