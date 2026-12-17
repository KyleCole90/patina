//! CanvasOperations::DataFixupConcerns::Auditing reports.
use crate::{Result, jobs};
use canvas_jobs::{
    queue::Strand,
    ruby::{PerformableMethod as Method, RubyOptions, RubyValue as R, Sender, Target},
};
use canvas_web_core::{
    file_store::{LocalStore, md5_hex},
    routes::auth::crypto::canvas_slug,
};
use chrono::{TimeDelta, Utc};
use sqlx::{PgConnection, query_as, query_scalar};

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
    let shard = jobs::shard(db).await?;
    let account = jobs::context(db).await?.ok_or("Missing audit account")?;
    let folder = folder(db, account, local).await?;
    let namespace = if local {
        format!("_localstorage_/account_{account}")
    } else {
        format!("account_{account}")
    };
    let store = LocalStore::from_env(false).map_err(|_| "Invalid audit file storage")?;
    for (part, bytes) in body.as_bytes().chunks(5 * 1024 * 1024).enumerate() {
        let name = format!(
            "instructure_data_fixup/{}/shards/{shard}.part{part}",
            jobs::operation_name(class)
        );
        let md5 = md5_hex(bytes);
        let existing:Option<(i64,String)>=query_as("SELECT id,filename FROM attachments WHERE namespace=$1 AND md5=$2 AND size=$3 AND file_state='available' AND root_attachment_id IS NULL ORDER BY id LIMIT 1")
            .bind(&namespace).bind(&md5).bind(bytes.len() as i64).fetch_optional(&mut *db).await?;
        let (root, file) = match existing {
            Some((id, file)) => (Some(id), file),
            None => (None, name.replace('/', "_")),
        };
        let id:i64=query_scalar("INSERT INTO attachments(context_type,context_id,root_account_id,folder_id,size,content_type,filename,display_name,uuid,file_state,workflow_state,namespace,md5,position,root_attachment_id,created_at,updated_at,modified_at)
            VALUES('Account',$1,$1,$2,$3,'text/plain',$4,$5,$6,'available','processed',$7,$8,(SELECT coalesce(max(position),0)+1 FROM attachments WHERE folder_id=$2),$9,now(),now(),now()) RETURNING id")
            .bind(account).bind(folder).bind(bytes.len() as i64).bind(&file).bind(name).bind(canvas_slug(None,40)).bind(&namespace).bind(md5).bind(root).fetch_one(&mut *db).await?;
        if root.is_none() {
            store.write(id, &file, bytes)?;
            jobs::send(
                db,
                Method::on_record("Attachment", id, "infer_encoding").sender(sender),
                RubyOptions::default(),
            )
            .await?;
        }
        let now = Utc::now();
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
    let row:Option<(String,Option<i64>)>=query_as("SELECT filename,root_attachment_id FROM attachments WHERE id=$1 AND context_type='Account' AND display_name LIKE 'instructure_data_fixup/%' FOR UPDATE").bind(id).fetch_optional(&mut *db).await?;
    let Some((name, root)) = row else {
        return Ok(());
    };
    if !name.starts_with("instructure_data_fixup_") || name.contains('/') {
        return Err("Invalid audit path".into());
    }
    if root.is_none() {
        let store = LocalStore::from_env(false).map_err(|_| "Invalid audit file storage")?;
        let next: Option<i64> = query_scalar(
            "SELECT id FROM attachments WHERE root_attachment_id=$1 ORDER BY id LIMIT 1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *db)
        .await?;
        if let Some(next) = next {
            let bytes = store.read(id, &name)?;
            store.write(next, &name, &bytes)?;
            sqlx::query("UPDATE attachments SET root_attachment_id=NULLIF($2,id) WHERE root_attachment_id=$1").bind(id).bind(next).execute(&mut *db).await?;
        }
        if let Err(e) = std::fs::remove_file(store.full_filename(id, &name))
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
    let row:Option<(i64,String)>=query_as("SELECT coalesce(root_attachment_id,id),filename FROM attachments WHERE id=$1 AND encoding IS NULL").bind(id).fetch_optional(&mut *db).await?;
    let Some((root, name)) = row else {
        return Ok(());
    };
    if std::path::Path::new(&name).file_name() != Some(std::ffi::OsStr::new(&name)) {
        return Err("Invalid attachment filename".into());
    }
    let store = LocalStore::from_env(local).map_err(|_| "Invalid file storage")?;
    let data = store.read(root, &name)?;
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
