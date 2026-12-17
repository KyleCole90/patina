//! CanvasOperations::DataFixupConcerns::Auditing reports.
use crate::{Result, jobs};
use canvas_db::files_store::AttachmentRow;
use canvas_jobs::{
    queue::Strand,
    ruby::{PerformableMethod as Method, RubyOptions, RubyValue as R, Sender, Target},
};
use canvas_web_core::{
    canvas_http,
    file_store::{LocalStore, instfs_credentials, instfs_direct_upload, instfs_read_attachment, md5_hex},
    routes::{auth::crypto::canvas_slug, files::safe_domain::sign_hs512},
};
use chrono::{NaiveDateTime, TimeDelta, Utc};
use sqlx::{PgConnection, query_as, query_scalar};
use std::time::Duration;

fn test_mode() -> bool {
    std::env::var("CANVAS_TEST_SERVER_MODE").as_deref() == Ok("1")
        || std::env::var("RAILS_ENV").as_deref() == Ok("test")
}

fn stub_row(
    id: i64,
    filename: String,
    display_name: Option<String>,
    namespace: Option<String>,
    instfs_uuid: Option<String>,
) -> AttachmentRow {
    AttachmentRow {
        id,
        context_id: None,
        context_type: Some("Account".into()),
        size: None,
        folder_id: None,
        content_type: Some("text/plain".into()),
        filename: Some(filename),
        uuid: None,
        display_name,
        created_at: None,
        updated_at: None,
        workflow_state: Some("processed".into()),
        user_id: None,
        locked: None,
        file_state: Some("available".into()),
        deleted_at: None,
        position: None,
        lock_at: None,
        unlock_at: None,
        could_be_locked: None,
        root_attachment_id: None,
        cloned_item_id: None,
        migration_id: None,
        namespace,
        media_entry_id: None,
        md5: None,
        encoding: None,
        replacement_attachment_id: None,
        usage_rights_id: None,
        modified_at: None,
        instfs_uuid,
        root_account_id: None,
        category: "uncategorized".into(),
        visibility_level: "inherit".into(),
        only_visible_to_overrides: false,
    }
}

async fn instfs_enabled(db: &mut PgConnection, test: bool) -> Result<Option<(String, Vec<u8>)>> {
    let Some(creds) = instfs_credentials(test)? else {
        return Ok(None);
    };
    let enabled: Option<bool> = query_scalar(
        "SELECT NOT COALESCE(disabled, false) FROM plugin_settings WHERE name = 'inst_fs' LIMIT 1",
    )
    .fetch_optional(&mut *db)
    .await?;
    Ok(enabled.unwrap_or(false).then_some(creds))
}

async fn instfs_delete(host: &str, secret: &[u8], uuid: &str, now: NaiveDateTime) -> Result<()> {
    let now_unix = now.and_utc().timestamp();
    let claims = serde_json::json!({
        "iat": now_unix,
        "resource": format!("/files/{uuid}"),
        "exp": now_unix + 300,
    });
    let token = sign_hs512(&claims, secret);
    let url = format!("{}/files/{uuid}?token={token}", host.trim_end_matches('/'));
    let resp = canvas_http::send_with_headers("DELETE", &url, &[], b"", Duration::from_secs(30))
        .await
        .map_err(|e| format!("InstFS DELETE failed: {e:?}"))?;
    if resp.status != 200 {
        eprintln!(
            "InstFS file deletion failed for {uuid}: HTTP {} {}",
            resp.status,
            String::from_utf8_lossy(&resp.body)
        );
    }
    Ok(())
}

async fn folder(db: &mut PgConnection, account: i64, local: bool) -> Result<i64> {
    let mut parent = None;
    for (name, path) in [("files", "files"), ("unfiled", "files/unfiled")] {
        let existing:Option<i64>=query_scalar("SELECT id FROM folders WHERE context_type='Account' AND context_id=$1 AND full_name=$2 AND workflow_state<>'deleted' ORDER BY id LIMIT 1 FOR UPDATE")
            .bind(account).bind(path).fetch_optional(&mut *db).await?;
        let child = parent.is_some();
        parent=Some(match existing {
            Some(id)=>id,
            None=>query_scalar("INSERT INTO folders(context_id,context_type,name,full_name,workflow_state,parent_folder_id,root_account_id,position,created_at,updated_at)
                VALUES($1,'Account',$2,$3,'visible',$4,$1,CASE WHEN $4::bigint IS NOT NULL THEN 1 END,now(),now()) RETURNING id")
                .bind(account).bind(name).bind(path).bind(parent).fetch_one(&mut *db).await?,
        });
        if !local && child && existing.is_none() {
            queue_permissions(db, parent.unwrap()).await?;
        }
    }
    Ok(parent.unwrap())
}

pub async fn write(
    db: &mut PgConnection,
    class: &str,
    body: &str,
    local: bool,
    receiver: Option<&R>,
) -> Result<()> {
    if body.is_empty() {
        return Ok(());
    }
    let sender = if local {
        Sender::SelfObject
    } else {
        Sender::Bypass
    };
    let test = test_mode();
    let shard = jobs::shard(db).await?;
    let account = jobs::context(db).await?.ok_or("Missing audit account")?;
    let folder = folder(db, account, local).await?;
    let store = LocalStore::from_env(test).map_err(|_| "Invalid audit file storage")?;
    let is_s3 = store
        .s3_object(&stub_row(0, String::new(), None, None, None))
        .is_some();
    let instfs = instfs_enabled(db, test).await?;
    let namespace = if is_s3 || !local {
        format!("account_{account}")
    } else {
        format!("_localstorage_/account_{account}")
    };
    for (part, bytes) in body.as_bytes().chunks(5 * 1024 * 1024).enumerate() {
        let now = Utc::now();
        let name = format!(
            "instructure_data_fixup/{}/shards/{shard}.part{part}",
            jobs::operation_name(class)
        );
        let default_file = if is_s3 {
            name.replace('/', "%2F")
        } else {
            name.replace('/', "_")
        };
        let id = if let Some((host, secret)) = &instfs {
            let instfs_uuid = instfs_direct_upload(
                host,
                secret,
                &name,
                "text/plain",
                bytes,
                now.naive_utc(),
                test,
            )
            .await?;
            query_scalar::<_, i64>(
                "INSERT INTO attachments(context_type,context_id,root_account_id,folder_id,size,content_type,filename,display_name,uuid,file_state,workflow_state,namespace,md5,position,root_attachment_id,instfs_uuid,created_at,updated_at,modified_at)
                VALUES('Account',$1,$1,$2,$3,'text/plain',$4,$5,$6,'available','processed',$7,NULL,(SELECT coalesce(max(position),0)+1 FROM attachments WHERE folder_id=$2),NULL,$8,now(),now(),now()) RETURNING id",
            )
            .bind(account)
            .bind(folder)
            .bind(bytes.len() as i64)
            .bind(&default_file)
            .bind(&name)
            .bind(canvas_slug(None, 40))
            .bind(&namespace)
            .bind(&instfs_uuid)
            .fetch_one(&mut *db)
            .await?
        } else {
            let md5 = md5_hex(bytes);
            let existing: Option<(i64, String)> = query_as("SELECT id,filename FROM attachments WHERE namespace=$1 AND md5=$2 AND size=$3 AND file_state='available' AND root_attachment_id IS NULL ORDER BY id LIMIT 1")
                .bind(&namespace).bind(&md5).bind(bytes.len() as i64).fetch_optional(&mut *db).await?;
            let (root, file) = match existing {
                Some((id, file)) => (Some(id), file),
                None => (None, default_file),
            };
            let id: i64 = query_scalar("INSERT INTO attachments(context_type,context_id,root_account_id,folder_id,size,content_type,filename,display_name,uuid,file_state,workflow_state,namespace,md5,position,root_attachment_id,created_at,updated_at,modified_at)
                VALUES('Account',$1,$1,$2,$3,'text/plain',$4,$5,$6,'available','processed',$7,$8,(SELECT coalesce(max(position),0)+1 FROM attachments WHERE folder_id=$2),$9,now(),now(),now()) RETURNING id")
                .bind(account).bind(folder).bind(bytes.len() as i64).bind(&file).bind(&name).bind(canvas_slug(None,40)).bind(&namespace).bind(md5).bind(root).fetch_one(&mut *db).await?;
            if root.is_none() {
                let row = stub_row(id, file.clone(), Some(name.clone()), Some(namespace.clone()), None);
                if let Some((bucket, key)) = store.s3_object(&row) {
                    bucket.put_bytes(&key, "text/plain", bytes, now.naive_utc()).await?;
                } else {
                    store.write(id, &file, bytes)?;
                }
                jobs::send(
                    db,
                    Method::on_record("Attachment", id, "infer_encoding").sender(sender),
                    RubyOptions::default(),
                )
                .await?;
            }
            id
        };
        let mut pm = jobs::operation(
            class,
            shard,
            Some(account),
            now.timestamp(),
            None,
            "delete_audit_attachment",
        )
        .arg(jobs::record("Attachment", id))
        .sender(sender);
        // Process-range jobs retain the original operation time, context
        // and any registration list memoized before scheduling the range.
        if let Some(R::Object { class, ivars }) = receiver {
            pm.object = Target::Object {
                class: class.clone(),
                ivars: ivars.clone(),
            };
        } else if class == "DataFixup::Lti::BackfillForcedOnRegistrations"
            && let Target::Object { ivars, .. } = &mut pm.object
        {
            ivars.push(forced_records(&forced_ids(db).await?));
        }
        let opts = RubyOptions {
            run_at: Some(now.naive_utc() + TimeDelta::days(90)),
            strand: Strand::N("data_fixup_audit_cleanup".into(), None),
            singleton: Some(format!(
                "data_fixup_audit_cleanup/{}",
                canvas_db::shards::global_id(shard, id)
            )),
            ..Default::default()
        };
        jobs::send(db, pm, opts).await?;
    }
    Ok(())
}

pub async fn expire(db: &mut PgConnection, id: i64) -> Result<()> {
    let row: Option<(String, Option<i64>, Option<String>, Option<String>)> = query_as(
        "SELECT filename,root_attachment_id,namespace,instfs_uuid FROM attachments WHERE id=$1 AND context_type='Account' AND display_name LIKE 'instructure_data_fixup/%' FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    let Some((name, root, namespace, instfs_uuid)) = row else {
        return Ok(());
    };
    if !(name.starts_with("instructure_data_fixup_") || name.starts_with("instructure_data_fixup%2F"))
        || name.contains('/')
    {
        return Err("Invalid audit path".into());
    }
    // `delete_audit_attachment` is `destroy_content` + `destroy_permanently!`:
    // a deduplicated child raises, and a root with children loses its content
    // before the row delete hits the root_attachment_id foreign key.
    if root.is_some() {
        return Err("must be a root_attachment".into());
    }
    let test = test_mode();
    let now = Utc::now().naive_utc();
    if let Some(uuid) = instfs_uuid {
        if let Some((host, secret)) = instfs_credentials(test)? {
            let _ = instfs_delete(&host, &secret, &uuid, now).await;
        }
    } else {
        let store = LocalStore::from_env(test).map_err(|_| "Invalid audit file storage")?;
        let att = stub_row(id, name.clone(), None, namespace.clone(), None);
        if let Some((bucket, key)) = store.s3_object(&att) {
            let (url, _) = bucket.maintenance_url(&key, now, None);
            let resp = canvas_http::send_with_headers("DELETE", &url, &[], b"", Duration::from_secs(30))
                .await
                .map_err(|e| format!("S3 DELETE {key}: {e:?}"))?;
            if !((200..300).contains(&resp.status) || resp.status == 404) {
                return Err(format!("S3 DELETE {key} returned HTTP {}", resp.status).into());
            }
        } else if let Err(e) = std::fs::remove_file(store.full_filename(id, &name))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(e.into());
        }
    }
    sqlx::query("DELETE FROM attachments WHERE id=$1")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn infer_encoding(db: &mut PgConnection, id: i64, local: bool) -> Result<()> {
    let row: Option<(i64, String, Option<String>, Option<String>, Option<String>)> = query_as(
        "SELECT coalesce(root_attachment_id,id),filename,display_name,namespace,instfs_uuid FROM attachments WHERE id=$1 AND encoding IS NULL",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    let Some((root, name, display_name, namespace, instfs_uuid)) = row else {
        return Ok(());
    };
    let test = local && test_mode();
    let now = Utc::now().naive_utc();
    let att = stub_row(root, name.clone(), display_name, namespace, instfs_uuid.clone());
    let data = if instfs_uuid.is_some() {
        instfs_read_attachment(&att, test, now).await?
    } else {
        let store = LocalStore::from_env(test).map_err(|_| "Invalid file storage")?;
        if let Some((bucket, key)) = store.s3_object(&att) {
            bucket.get_bytes(&key, now).await?
        } else {
            if std::path::Path::new(&name).file_name() != Some(std::ffi::OsStr::new(&name)) {
                return Err("Invalid attachment filename".into());
            }
            store.read(root, &name)?
        }
    };
    let encoding = if std::str::from_utf8(&data).is_ok() {
        "UTF-8"
    } else {
        ""
    };
    sqlx::query("UPDATE attachments SET encoding=$1 WHERE id=$2 AND encoding IS NULL")
        .bind(encoding)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn forced_ids(db: &mut PgConnection) -> Result<Vec<i64>> {
    let ids:Vec<i64>=query_scalar("SELECT r.id FROM lti_registrations r JOIN lti_registration_account_bindings b ON b.registration_id=r.id AND b.account_id=r.account_id
                WHERE r.account_id=(SELECT value::bigint FROM settings WHERE name='site_admin_account_id')
                AND r.workflow_state='active' AND b.workflow_state='on'
                AND NOT EXISTS(SELECT FROM lti_ims_registrations i WHERE i.lti_registration_id=r.id) ORDER BY r.id").fetch_all(&mut *db).await?;

    Ok(ids)
}
pub fn forced_records(ids: &[i64]) -> (R, R) {
    (
        R::Str("forced_on_registrations".into()),
        R::Array(
            ids.iter()
                .map(|&id| jobs::record("Lti::Registration", id))
                .collect(),
        ),
    )
}

async fn queue_permissions(db: &mut PgConnection, id: i64) -> Result<()> {
    let gid = canvas_db::shards::global_id(jobs::shard(db).await?, id);
    jobs::send(
        db,
        Method::on_record("Folder", id, "clear_downstream_permissions"),
        RubyOptions {
            singleton: Some(format!("clear_downstream_permissions_{gid}")),
            ..Default::default()
        },
    )
    .await
}
pub async fn permissions(db: &mut PgConnection, id: i64) -> Result<()> {
    sqlx::query(
        "UPDATE attachments SET updated_at=now() WHERE folder_id=$1 AND file_state<>'deleted'",
    )
    .bind(id)
    .execute(&mut *db)
    .await?;
    let children:Vec<i64>=query_scalar("SELECT id FROM folders WHERE parent_folder_id=$1 AND workflow_state<>'deleted' ORDER BY id").bind(id).fetch_all(&mut *db).await?;
    for child in children {
        queue_permissions(db, child).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::{Connection, PgConnection};

    #[tokio::test(flavor = "current_thread")]
    #[ignore]
    async fn audit_lifecycle_harness() {
        let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
        let op = std::env::var("AUDIT_GATE_OP").expect("AUDIT_GATE_OP");
        let mut conn = PgConnection::connect(&url).await.expect("connect");
        match op.as_str() {
            "write" => {
                let class = std::env::var("AUDIT_CLASS")
                    .unwrap_or_else(|_| "DataFixup::Lti::SetRegistrationInactiveForOffBindings".into());
                let body = std::env::var("AUDIT_BODY").unwrap_or_else(|_| "1\n2\n".into());
                let local = std::env::var("AUDIT_LOCAL").as_deref() == Ok("1");
                write(&mut conn, &class, &body, local, None).await.expect("write");
            }
            "infer" => {
                let id: i64 = std::env::var("AUDIT_ID").expect("AUDIT_ID").parse().unwrap();
                let local = std::env::var("AUDIT_LOCAL").as_deref() == Ok("1");
                infer_encoding(&mut conn, id, local).await.expect("infer_encoding");
            }
            "expire" => {
                let id: i64 = std::env::var("AUDIT_ID").expect("AUDIT_ID").parse().unwrap();
                expire(&mut conn, id).await.expect("expire");
            }
            other => panic!("unknown AUDIT_GATE_OP: {other}"),
        }
    }
}
