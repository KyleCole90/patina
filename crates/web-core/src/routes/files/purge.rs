//! Attachment#destroy_permanently_plus for generated reports and archives.
//! Only a root attachment owns its backing file. Promote another copy before
//! removing a root so the remaining references continue to resolve.
use crate::api::{Call, Fallback};
use crate::file_store::LocalStore;
use canvas_db::files_store as db;
use serde_json::{Value, json};

pub struct InstFs {
    pub host: String,
    pub secret: Vec<u8>,
    pub now: i64,
}

impl InstFs {
    pub fn load(call: &Call) -> Result<Self, Fallback> {
        let config = crate::inst_access::credentials_section("inst_fs", call.ctx.app.test_mode);
        let host = config
            .as_ref()
            .and_then(|c| c["app_host"].as_str())
            .unwrap_or_default();
        let secret = match config
            .as_ref()
            .and_then(|c| c["secret"].as_str())
            .and_then(|s| s.split_whitespace().next())
        {
            Some(value) => canvas_core::security::ruby_decode64(value),
            None => crate::security_yml::jwt_encryption_key()?
                .as_bytes()
                .to_vec(),
        };
        Ok(Self {
            host: host.to_owned(),
            secret,
            now: call.ctx.clock.now().timestamp(),
        })
    }

    pub fn signed_url(&self, path: &str) -> String {
        let token = super::safe_domain::sign_hs512(
            &json!({"iat":self.now,"resource":path,"exp":self.now+300}),
            &self.secret,
        );
        format!("{}{path}?token={token}", self.host)
    }

    pub async fn duplicate(&self, uuid: &str, test: bool) -> Result<String, Fallback> {
        self.duplicate_file(uuid, test)
            .await
            .map_err(|(class, message)| Fallback::after_write(crate::after_write::RubyError { class, message }))
    }

    /// `InstFS.duplicate_file`. Errors are the Ruby exception's class and
    /// message: transport errors, or `InstFS::DuplicationError`.
    pub async fn duplicate_file(&self, uuid: &str, test: bool) -> Result<String, (&'static str, String)> {
        let url = self.signed_url(&format!("/files/{uuid}/duplicate"));
        let response = crate::canvas_http::request_full("POST", &url, 4, test)
            .await
            .map_err(|e| crate::canvas_http::ruby_error(&e, &url))?;
        if response.status == 201
            && let Ok(data) = serde_json::from_slice::<Value>(&response.body)
            && let Some(id) = data["id"].as_str()
        {
            return Ok(id.to_owned());
        }
        Err((
            "InstFS::DuplicationError",
            format!(
                "received code \"{}\" from service, with message \"{}\"",
                response.status,
                String::from_utf8_lossy(&response.body)
            ),
        ))
    }

    /// `InstFS.authenticated_url(attachment, internal: true)`: the file at
    /// `/files/<uuid>/<display name>` under an access token.
    pub fn access_url(&self, uuid: &str, display_name: Option<&str>) -> String {
        let mut path = format!("/files/{uuid}");
        if let Some(name) = display_name {
            path.push('/');
            // Addressable::URI.encode_component(name, UNRESERVED)
            for b in name.bytes() {
                if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                    path.push(b as char);
                } else {
                    path.push_str(&format!("%{b:02X}"));
                }
            }
        }
        let claims = json!({"iat":self.now,"user_id":null,"resource":path,"host":null,
            "jti":crate::page::uuid_v4(),"internal":true,"exp":self.now+86_400});
        let token = super::safe_domain::sign_hs512(&claims, &self.secret);
        format!("{}{path}?token={token}", self.host)
    }

    /// The credentials' `inst_fs` app_host and first secret, signing at `now`.
    pub fn configured(test: bool, now: i64) -> Result<Self, Fallback> {
        let (host, secret) = super::safe_domain::instfs_config(test)?;
        Ok(Self { host, secret, now })
    }

    /// `InstFS.delete_file`: `CanvasHttp.delete`, raising its transport errors
    /// and `InstFS::DeletionError` on any status but 200. Errors are the Ruby
    /// exception's class and message.
    pub async fn delete_file(&self, uuid: &str, test: bool) -> Result<(), (&'static str, String)> {
        let url = self.signed_url(&format!("/files/{uuid}"));
        let response = crate::canvas_http::request_full("DELETE", &url, 3, test)
            .await
            .map_err(|e| crate::canvas_http::ruby_error(&e, &url))?;
        if response.status != 200 {
            return Err((
                "InstFS::DeletionError",
                format!(
                    "received code \"{}\" from service, with message \"{}\"",
                    response.status,
                    String::from_utf8_lossy(&response.body)
                ),
            ));
        }
        Ok(())
    }

    /// `Attachment#destroy_content`: rescues only `InstFS::DeletionError`.
    pub async fn delete(&self, uuid: &str, test: bool) -> Result<(), Fallback> {
        match self.delete_file(uuid, test).await {
            Ok(()) => Ok(()),
            Err(("InstFS::DeletionError", message)) => {
                tracing::warn!(message, "InstFS file deletion failed");
                Ok(())
            }
            Err((class, message)) => Err(Fallback::after_write(crate::after_write::RubyError { class, message })),
        }
    }
}

pub async fn purge_generated_attachment(call: &Call, id: i64) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(row) = db::attachment_by_id(pool, id).await? else {
        return Ok(());
    };
    let now = call.ctx.clock.now_naive();
    let root = row.root_attachment_id.is_none();
    let broken = root && row.file_state.as_deref() == Some("broken");
    let promote = if root && !broken {
        db::first_attachment_child(pool, id).await?
    } else {
        None
    };
    let mut copy = None;
    let mut replacement = None;
    let mut unlink = None;
    if root && let Some(name) = row.filename.as_deref() {
        let test = call.ctx.app.test_mode;
        if let Some(uuid) = &row.instfs_uuid {
            let inst = InstFs::load(call)?;
            if promote.is_some() {
                copy = Some(inst.duplicate(uuid, test).await?);
            }
            inst.delete(uuid, test).await?;
        } else {
            let store = LocalStore::from_env(test)?;
            if std::path::Path::new(name)
                .file_name()
                .and_then(|v| v.to_str())
                != Some(name)
            {
                return Err(Fallback::raised(
                    "ArgumentError",
                    "invalid attachment filename".into(),
                ));
            }
            if let Some(child) = promote {
                let bytes = store.read(id, name).map_err(Fallback::after_write)?;
                let fresh = crate::file_store::replacement_filename(name, now);
                store.write(child, &fresh, &bytes).map_err(Fallback::after_write)?;
                replacement = Some(fresh);
            }
            unlink = Some(store.full_filename(id, name));
        }
    }
    let promoted = db::purge_generated_attachment(
        pool, id, broken, promote, copy.as_deref(), replacement.as_deref(), now,
    )
        .await
        .map_err(Fallback::after_write)?;
    if let Some((child, context, cid, infer_encoding)) = promoted {
        if let (Some(kind), Some(cid)) = (context, cid) {
            db::touch_context(pool, &kind, cid, now).await.map_err(Fallback::after_write)?;
        }
        if infer_encoding {
            let shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
            let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
            crate::file_store::enqueue_infer_encoding(&mut conn, child, shard, now).await?;
        }
    }
    if let Some(path) = unlink {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}
