//! The part of `routes::files::canvadoc_session` other areas use; the rest is in
//! rust/crates/web-files/src/routes/files/canvadoc_session.rs.

use crate::routes::submissions::canvadoc_links;
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::canvadoc_rows as docs;
use canvas_policy::ids::AccountId;
use serde_json::json;
use serde_json::Value;
use crate::api;
use crate::api::{Call, Fallback};

pub fn plain(status: StatusCode, body: &'static str) -> Response {
    use axum::response::IntoResponse;
    let mut res = (status, body).into_response();
    res.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    res
}

pub async fn enabled(call: &Call, id: i64) -> Result<Option<canvas_core::yaml::Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(settings) = docs::canvadocs_settings(pool).await? else {
        return Ok(None);
    };
    let Some(att) = docs::canvadoc_attachments(pool, &[id]).await?.pop() else {
        return Ok(None);
    };
    let mut perm = super::FilePerm::load(call, Default::default()).await?;
    let root = AccountId(call.ctx.domain_root_account.id);
    let iwork = perm
        .ask(|p| p.feature_enabled(root, "docviewer_enable_iwork_files"))
        .await?;
    if !canvadoc_links::canvadocable(&att, iwork) {
        return Ok(None);
    }
    Ok(Some(api::raised::yaml(
        settings.as_deref().unwrap_or("{}"),
    )?))
}

pub struct Client {
    pub url: String,
    pub authorization: String,
}

impl Client {
    pub async fn post(&self, call: &Call, endpoint: &str, data: Value) -> Result<Value, Response> {
        let url = format!("{}/{endpoint}", self.url);
        let headers = [
            ("Authorization", self.authorization.as_str()),
            ("Content-Type", "application/json"),
        ];
        let body = data.to_string();
        let result = crate::canvas_http::timeout_protection(
            call.ctx.app.db.default_pool(),
            "canvadocs",
            call.ctx.app.test_mode,
            call.ctx.clock.clone(),
            crate::canvas_http::post_with_headers(&url, &headers, body.as_bytes()),
        )
        .await;
        let unavailable = || {
            plain(
                StatusCode::SERVICE_UNAVAILABLE,
                "Service is currently unavailable. Try again later.",
            )
        };
        let Ok(Some(Ok(response))) = result else {
            return Err(unavailable());
        };
        match response.status {
            200..=209 => serde_json::from_slice(&response.body).map_err(|_| unavailable()),
            400 => Err(plain(StatusCode::BAD_REQUEST, "Canvadocs Bad Request")),
            500 | 502..=504 => Err(unavailable()),
            _ => Err(plain(
                StatusCode::SERVICE_UNAVAILABLE,
                "Unknown Canvadocs Error",
            )),
        }
    }
}

pub fn client_for(config: &canvas_core::yaml::Value) -> Client {
    Client {
        url: config
            .get("base_url")
            .and_then(|v| v.as_str())
            .unwrap_or("https://view-api.box.com/1")
            .into(),
        authorization: format!(
            "Token {}",
            config
                .get("api_key")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
        ),
    }
}

/// AbstractAssignment#start_canvadocs_render runs after saving a changed
/// annotatable_attachment_id. Failed conversions are retried by Attachment.
pub async fn render_annotation(call: &Call, id: i64) -> Result<(), Fallback> {
    use canvas_jobs::{queue, ruby::{self, PerformableMethod, RubyJob, RubyValue, Sender}};
    let pool = call.ctx.app.db.default_pool();
    let Some(config) = enabled(call, id).await? else { return Ok(()) };
    let now = call.ctx.clock.now_naive();
    let doc = match docs::document(pool, id).await? {
        Some(d) if d.document_id.is_some() && d.process_state.as_deref() != Some("error") => return Ok(()),
        Some(d) => d,
        None => docs::create_document(pool, id, now).await?,
    };
    let att = canvas_db::files_store::attachment_by_id(pool, id).await?.ok_or(Fallback::AFTER_WRITE)?;
    if doc.document_id.is_none() {
        let mut perm = super::FilePerm::load(call, Default::default()).await?;
        let url = super::public_download_url(call, &mut perm, &att, None).await?;
        let annotations = config.get("annotations_supported").is_some_and(|v| v.as_bool() == Some(true) || v.as_str() == Some("true"));
        let mut data = json!({"url":url, "preferred_plugins":["pdfjs"]});
        if annotations {
            data["annotatable"] = json!(true);
        }
        let response = client_for(&config).post(call, "documents", data).await.unwrap_or(Value::Null);
        let Some(remote) = response["id"].as_str() else {
            docs::upload_failed(pool, id, now).await?;
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_record("Attachment", id, "submit_to_canvadocs")
                    .sender(Sender::SelfObject)
                    .arg(RubyValue::Int(2))
                    .kwarg("preferred_plugins", RubyValue::Array(vec![RubyValue::Str("pdfjs".into())]))
                    .kwarg("wants_annotation", RubyValue::Bool(true)),
            );
            let opts = ruby::RubyOptions {
                priority: queue::priority::LOW,
                strand: queue::Strand::N("canvadocs_retries".into(), None),
                shard_id: ruby::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
                run_at: Some(now + chrono::Duration::minutes(5)),
                ..Default::default()
            };
            let mut conn = pool.acquire().await?;
            ruby::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
            return Ok(());
        };
        docs::annotation_upload(pool, doc.id, remote, response["status"].as_str(), annotations, now).await?;
    }
    docs::processing(pool, id, now).await?;
    if let (Some(kind), Some(cid)) = (att.context_type.as_deref(), att.context_id) {
        canvas_db::files_store::touch_context(pool, kind, cid, now).await?;
    }
    Ok(())
}
