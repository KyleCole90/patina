//! Kaltura bulk migration and submission media discovery.
use super::{
    Call, Env, JobError, PerformableMethod, R, RubyJob, RubyOptions, job_error, media, record,
    ruby, string_id,
};
use canvas_db::{files_store, media_objects_rows as store};
use canvas_jobs::{queue::priority, ruby::Sender};
use canvas_web_core::{api::paginate::ruby_to_i, canvas_http, routes::files::kaltura};
use chrono::TimeDelta;

struct Entry<'a> {
    media_id: &'a str,
    title: Option<&'a str>,
    user: Option<i64>,
    context: Option<&'a str>,
    context_id: Option<i64>,
    root: Option<i64>,
    attachment: Option<i64>,
}

async fn insert(env: &Env<'_>, call: &Call, item: Entry<'_>) -> Result<(), JobError> {
    let mut tx = env.pool.begin().await?;
    // before_create needs a content type to validate a new attachment. The
    // discovery and CSV callers supply no type until retrieve_details runs.
    if item.attachment.is_none()
        && matches!(item.context, Some("User" | "Account" | "Group" | "Course"))
        && !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM attachments WHERE media_entry_id=$1)",
        )
        .bind(item.media_id)
        .fetch_one(&mut *tx)
        .await?
    {
        return Err(JobError::new(
            "Validation failed: File data could not be found",
        ));
    }
    let id:i64=sqlx::query_scalar("INSERT INTO media_objects (media_id,title,workflow_state,user_id,context_type,context_id,root_account_id,attachment_id,created_at,updated_at)
        VALUES ($1,$2,'active',$3,$4,$5,$6,$7,$8,$8) RETURNING id")
        .bind(item.media_id).bind(item.title).bind(item.user).bind(item.context).bind(item.context_id).bind(item.root).bind(item.attachment).bind(env.now()).fetch_one(&mut *tx).await?;
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("MediaObject", id, "retrieve_details_ensure_codecs").sender(
            if env.local {
                Sender::SelfObject
            } else {
                Sender::Bypass
            },
        ),
    );
    ruby::enqueue(
        &mut tx,
        &job,
        &RubyOptions {
            shard_id: call.shard_id,
            ..Default::default()
        },
        env.now(),
    )
    .await
    .map_err(|e| JobError::new(format!("queue media details: {e:?}")))?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn create(env: &Env<'_>, call: &Call, id: &str) -> Result<(), JobError> {
    let client = media::client(env).await?;
    let info = client.media_get(id).await.map_err(job_error)?;
    if info
        .as_ref()
        .and_then(|node| kaltura::get(node, "id"))
        .is_none()
        || store::find_media_object_by_media_id(env.pool, id)
            .await?
            .is_some()
    {
        return Ok(());
    }
    let user = call
        .keyword("user")
        .filter(|v| !matches!(v, R::Nil))
        .map(|v| record(v, "User"))
        .transpose()?;
    let (context, context_id) = match call.keyword("context") {
        Some(R::ActiveRecord { class, id }) => (Some(class.as_str()), Some(*id)),
        None | Some(R::Nil) => (None, None),
        _ => return Err(JobError::new("invalid media context")),
    };
    insert(
        env,
        call,
        Entry {
            media_id: id,
            title: None,
            user,
            context,
            context_id,
            root: None,
            attachment: None,
        },
    )
    .await
}

fn attachment_id(original: &str) -> Option<i64> {
    original.trim().parse().ok().or_else(|| {
        form_urlencoded::parse(original.as_bytes())
            .find(|(k, _)| k == "attachment_id")
            .and_then(|(_, v)| v.parse().ok())
    })
}

async fn import(env: &Env<'_>, call: &Call, root: i64, row: &[String]) -> Result<(), JobError> {
    let Some(media_id) = row
        .len()
        .checked_sub(3)
        .and_then(|i| row.get(i))
        .filter(|s| !s.is_empty())
    else {
        return Ok(());
    };
    let att = match row.get(11).and_then(|id| attachment_id(id)) {
        Some(id) => files_store::attachment_by_id(env.pool, id).await?,
        None => None,
    };
    if let Some(a) = &att {
        sqlx::query("UPDATE attachments SET media_entry_id=$2,updated_at=$3 WHERE id=$1 AND media_entry_id IS DISTINCT FROM $2")
            .bind(a.id).bind(media_id).bind(env.now()).execute(env.pool).await?;
    }
    let user = att.as_ref().and_then(|a| a.user_id);
    let context = att.as_ref().and_then(|a| a.context_type.as_deref());
    let context_id = att.as_ref().and_then(|a| a.context_id);
    let attachment = att.as_ref().map(|a| a.id);
    let title = row.first().filter(|s| !s.is_empty()).map(String::as_str);
    let old: Option<i64> =
        sqlx::query_scalar("SELECT id FROM media_objects WHERE media_id=$1 ORDER BY id LIMIT 1")
            .bind(media_id)
            .fetch_optional(env.pool)
            .await?;
    if let Some(id) = old {
        sqlx::query("UPDATE media_objects SET root_account_id=COALESCE(root_account_id,$2),title=COALESCE(title,$3),user_id=COALESCE(user_id,$4),
            context_type=COALESCE($5,context_type,'Account'),context_id=COALESCE($6,context_id,$2),attachment_id=COALESCE($7,attachment_id),updated_at=$8
            WHERE id=$1 AND (root_account_id,title,user_id,context_type,context_id,attachment_id) IS DISTINCT FROM
            (COALESCE(root_account_id,$2),COALESCE(title,$3),COALESCE(user_id,$4),COALESCE($5,context_type,'Account'),COALESCE($6,context_id,$2),COALESCE($7,attachment_id))")
            .bind(id).bind(root).bind(title).bind(user).bind(context).bind(context_id).bind(attachment).bind(env.now()).execute(env.pool).await?;
        return Ok(());
    }
    insert(
        env,
        call,
        Entry {
            media_id,
            title,
            user,
            context: context.or(Some("Account")),
            context_id: context_id.or(Some(root)),
            root: Some(root),
            attachment,
        },
    )
    .await
}

pub(super) async fn refresh(
    env: &Env<'_>,
    call: &Call,
    upload: &R,
    ids: &[R],
    root: &R,
    attempt: &[R],
) -> Result<(), JobError> {
    let attempt = match attempt {
        [] => 0,
        [R::Int(n)] => *n,
        _ => return Err(JobError::new("invalid refresh attempt")),
    };
    let client = media::client(env).await?;
    let xml = client
        .get_request(
            "bulkUpload",
            "get",
            &[("ks", client.ks.clone()), ("id", Some(string_id(upload)))],
        )
        .await
        .map_err(job_error)?
        .ok_or_else(|| JobError::new("missing bulk upload result"))?;
    let node = kaltura::node_to_hash(&xml);
    let url = kaltura::get(&node, "logFileUrl")
        .ok_or_else(|| JobError::new("missing bulk upload URL"))?;
    let log = canvas_http::get(url, 5, env.local)
        .await
        .map_err(|e| JobError::new(format!("bulk upload log: {e:?}")))?;
    let rows = parse_log(
        std::str::from_utf8(&log.body).map_err(|_| JobError::new("invalid upload log encoding"))?,
    )?;
    if !rows.is_empty()
        && !rows[0]
            .first()
            .is_some_and(|s| s == "Log file is not ready")
    {
        let account = match string_id(root).parse::<i64>() {
            Ok(id) => canvas_db::accounts::find(env.pool, id).await?,
            Err(_) => None,
        };
        let root = match account {
            Some(a) => a.id,
            None => {
                canvas_web_core::site_admin::default_at(super::super::app(), env.now())
                    .await
                    .map_err(job_error)?
                    .id
            }
        };
        for row in &rows {
            import(env, call, root, row).await?;
        }
        return Ok(());
    }
    let max = canvas_db::settings::get(env.pool, "media_object_bulk_refresh_max_attempts").await?;
    if attempt >= ruby_to_i(max.as_deref().unwrap_or("5")) {
        let ids: Vec<i64> = ids
            .iter()
            .filter_map(|v| string_id(v).parse().ok())
            .collect();
        sqlx::query("UPDATE attachments SET media_entry_id=NULL WHERE id=ANY($1) OR root_attachment_id=ANY($1)").bind(ids).execute(env.pool).await?;
        return Ok(());
    }
    let wait = canvas_db::settings::get(env.pool, "media_object_bulk_refresh_wait_period").await?;
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("MediaObject", "refresh_media_files")
            .args(vec![
                upload.clone(),
                R::Array(ids.to_vec()),
                root.clone(),
                R::Int(attempt + 1),
            ])
            .sender(if env.local {
                Sender::SelfObject
            } else {
                Sender::Bypass
            }),
    );
    let opts = RubyOptions {
        shard_id: call.shard_id,
        priority: priority::LOW,
        run_at: Some(env.now() + TimeDelta::minutes(ruby_to_i(wait.as_deref().unwrap_or("30")))),
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, env.now())
        .await
        .map_err(|e| JobError::new(format!("queue bulk refresh: {e:?}")))?;
    Ok(())
}

// Kaltura's CSV log allows quoted titles containing newlines or double quotes.
fn parse_log(input: &str) -> Result<Vec<Vec<String>>, JobError> {
    let mut rows = vec![];
    let mut row = vec![];
    let mut field = String::new();
    let mut chars = input.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' if quoted || field.is_empty() => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\n' | '\r' if !quoted => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if quoted {
        return Err(JobError::new("unclosed CSV field"));
    }
    if !row.is_empty() || !field.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

#[test]
fn bulk_log_preserves_titles_and_decodes_partner_data() {
    let rows = parse_log("\"title, \"\"one\"\"\ntwo\",id,,\r\nnext,id2,,").unwrap();
    assert_eq!(rows[0], ["title, \"one\"\ntwo", "id", "", ""]);
    assert_eq!(rows[1], ["next", "id2", "", ""]);
    assert!(parse_log("\"bad").is_err());
    assert_eq!(attachment_id("42"), Some(42));
    assert_eq!(attachment_id("name=A&attachment_id=%34%32"), Some(42));
}
