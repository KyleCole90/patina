//! GoogleDocsCollaboration's per-request Drive connection. Signet refreshes
//! once, on the first document or ACL operation, even for an empty ACL.
use crate::{after_write::RubyError, api::{Call, Fallback}, canvas_http};
use canvas_db::groups_collab_store as gdb;
use serde_json::{Value, json};
use super::collab_conf_html::yaml_get_str_pub as yaml_str;

const TOKEN: &str = "https://oauth2.googleapis.com/token";
const FILES: &str = "https://www.googleapis.com/drive/v3/files";

pub(super) struct Drive(String);

fn connection(message: &str) -> RubyError {
    RubyError { class: "GoogleDrive::ConnectionException", message: message.into() }
}

fn transport(error: canvas_http::HttpError, url: &str) -> RubyError {
    let (class, message) = canvas_http::ruby_error(&error, url);
    RubyError { class, message }
}

impl Drive {
    pub(super) async fn connect(call: &Call, refresh: &str) -> Result<Self, RubyError> {
        let pool = call.ctx.app.db.default_pool();
        let plugin = canvas_db::google_drive_rows::google_drive_plugin(pool).await
            .map_err(|e| connection(&e.to_string()))?;
        let (id, secret) = match plugin {
            Some((settings, disabled)) if disabled != Some(true) => {
                let get = |key| yaml_str(settings.as_deref(), key);
                let secret = match get("client_secret_enc") {
                    Some(enc) => Some(canvas_core::security::decrypt_password(
                        &enc, &get("client_secret_salt").unwrap_or_default(), "instructure_plugin_setting",
                        &call.ctx.app.encryption_keys,
                    ).ok_or_else(|| RubyError { class: "OpenSSL::Cipher::CipherError", message: "bad decrypt".into() })?),
                    None => None,
                };
                (get("client_id"), secret)
            }
            _ => {
                let cfg = crate::routes::auth::otp_mail::config_file("google_drive")
                    .ok_or_else(|| connection("GoogleDrive is not configured"))?;
                (cfg["client_id"].as_str().map(str::to_owned), cfg["client_secret"].as_str().map(str::to_owned))
            }
        };
        let mut form = vec![("grant_type", "refresh_token"), ("refresh_token", refresh)];
        if let Some(id) = &id { form.push(("client_id", id)); }
        if let Some(secret) = &secret { form.push(("client_secret", secret)); }
        let body = form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
        let res = canvas_http::service_request("POST", TOKEN, &[("Content-Type", "application/x-www-form-urlencoded")], body.as_bytes()).await.map_err(|e| transport(e, TOKEN))?;
        let payload: Value = serde_json::from_slice(&res.body).unwrap_or_default();
        if (200..300).contains(&res.status)
            && let Some(access) = payload["access_token"].as_str()
        {
            return Ok(Self(format!("Bearer {access}")));
        }
        let body = String::from_utf8_lossy(&res.body);
        let mut msg = "Authorization failed.".to_owned();
        if !body.trim().is_empty() {
            msg.push_str(&format!("  Server message:\n{}", body.trim()));
        }
        Err(RubyError {
            class: "Google::Auth::AuthorizationError",
            message: format!("{msg} caused by {msg}"),
        })
    }

    async fn request(&self, method: &'static str, path: &str, body: Option<Value>) -> Result<Value, RubyError> {
        let url = format!("{FILES}{path}");
        let mut headers = vec![("Authorization", self.0.as_str())];
        let bytes = match body {
            Some(v) => {
                headers.push(("Content-Type", "application/json"));
                v.to_string().into_bytes()
            }
            None => vec![],
        };
        let res = canvas_http::service_request(method, &url, &headers, &bytes).await.map_err(|e| transport(e, &url))?;
        let data: Value = serde_json::from_slice(&res.body).unwrap_or_default();
        if (200..300).contains(&res.status) || (method == "DELETE" && res.status == 404) {
            return Ok(data);
        }
        Err(connection(data["error"]["message"].as_str().unwrap_or("Google Drive request failed")))
    }

    pub(super) async fn create(&self, title: &str) -> Result<(String, String, String), RubyError> {
        let body = json!({"mimeType": "application/vnd.google-apps.document", "name": title});
        let data = self.request("POST", "?fields=id%2CwebViewLink", Some(body)).await?;
        let id = data["id"].as_str().ok_or_else(|| connection("Missing file id"))?;
        let link = data["webViewLink"].as_str().ok_or_else(|| connection("Missing file URL"))?;
        Ok((id.into(), link.into(), json!({"id": id, "web_view_link": link}).to_string()))
    }

    pub(super) async fn delete(&self, doc: &str) -> Result<(), RubyError> {
        self.request("DELETE", &format!("/{}", document_id(doc)), None).await?;
        Ok(())
    }

    pub(super) async fn remove(&self, doc: &str, id: &str) -> Result<(), RubyError> {
        let path = format!("/{}/permissions/{}", document_id(doc), crate::api::params::cgi_escape(id));
        self.request("DELETE", &path, None).await?;
        Ok(())
    }

    pub(super) async fn add(&self, doc: &str, email: &str) -> Result<(), RubyError> {
        let body = json!({"emailAddress":email, "role":"writer", "type":"user"});
        self.request("POST", &format!("/{}/permissions", document_id(doc)), Some(body)).await?;
        Ok(())
    }
}

fn document_id(doc: &str) -> String {
    crate::api::params::cgi_escape(doc.rsplit(':').next().unwrap_or(doc))
}

/// A collaborator opening the document may have relinked their Drive account.
pub(super) async fn authorize(
    call: &Call, collaboration: &gdb::CollaborationFullRow, me: i64,
) -> Result<(), Fallback> {
    let Some(doc) = collaboration.document_id.as_deref() else { return Ok(()) };
    let pool = call.ctx.app.db.default_pool();
    let service = gdb::drive_service_id(pool, me).await?;
    let now = call.ctx.clock.now_naive();
    let Some((row, previous)) = gdb::drive_collaborator(pool, collaboration.id, me).await? else {
        let eligible = if collaboration.context_type == "Course" {
            gdb::course_potential_collaborator_ids_in(pool, collaboration.context_id, &[me]).await?
        } else {
            gdb::group_potential_collaborator_ids_in(pool, collaboration.context_id, &[me]).await?
        };
        if eligible.is_empty() { return Ok(()) }
        let mut tx = canvas_db::shards::begin_translated(pool, collaboration.context_id).await?;
        gdb::insert_collaborator_user(&mut tx, collaboration.id, me, service.as_deref(), now).await?;
        tx.commit().await?;
        return Ok(());
    };
    if previous == service { return Ok(()) }
    let Some(author) = collaboration.user_id else { return Ok(()) };
    let Some((Some(token), Some(_))) = canvas_db::google_drive_rows::google_drive_tokens(pool, author).await? else {
        return Err(Fallback::raised("GoogleDrive::NoTokenError", "User does not have a valid Google Docs token".into()));
    };
    let drive = Drive::connect(call, &token).await.map_err(Fallback::after_write)?;
    if let (Some(_), Some(id)) = (previous, &service) {
        drive.remove(doc, id).await.map_err(Fallback::after_write)?;
    }
    for email in gdb::drive_emails(pool, &[me], &[]).await? {
        drive.add(doc, &email).await.map_err(Fallback::after_write)?;
    }
    gdb::authorize_drive_collaborator(pool, row, service.as_deref(), now).await?;
    Ok(())
}
