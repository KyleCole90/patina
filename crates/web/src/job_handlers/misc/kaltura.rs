//! MediaObject.add_media_files (`app/models/kaltura_media_file_handler.rb`).
use crate::job_handlers::Call;
use canvas_db::{files_store, media_objects_rows as store};
use canvas_jobs::queue::priority;
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R, Sender};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::canvas_http;
use canvas_web_core::ctx::{Clock, Ctx};
use canvas_web_core::routes::files::{
    kaltura::{self, Client, SessionType},
    kaltura_config,
};
use chrono::TimeDelta;

fn collect_attachment_ids(arg: &R) -> Result<Vec<i64>, JobError> {
    match arg {
        R::ActiveRecord { class, id } if class == "Attachment" => Ok(vec![*id]),
        R::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    R::ActiveRecord { class, id } if class == "Attachment" => out.push(*id),
                    R::Int(id) => out.push(*id),
                    _ => return Err(JobError::new("Expected Attachment in array")),
                }
            }
            Ok(out)
        }
        R::Nil => Ok(Vec::new()),
        _ => Err(JobError::new("Expected Attachment or Array<Attachment>")),
    }
}

fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (i, ch) in name.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn parse_csv_log(input: &str) -> Result<Vec<Vec<String>>, JobError> {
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

fn attachment_id_from_original(original: &str) -> Option<i64> {
    original.trim().parse().ok().or_else(|| {
        form_urlencoded::parse(original.as_bytes())
            .find(|(k, _)| k == "attachment_id")
            .and_then(|(_, v)| v.parse().ok())
    })
}

async fn import_row(env: &Env<'_>, call: &Call, root: i64, row: &[String]) -> Result<(), JobError> {
    let Some(media_id) = row
        .len()
        .checked_sub(3)
        .and_then(|i| row.get(i))
        .filter(|s| !s.is_empty())
    else {
        return Ok(());
    };
    let att = match row.get(11).and_then(|id| attachment_id_from_original(id)) {
        Some(id) => files_store::attachment_by_id(env.pool, id).await?,
        None => None,
    };
    if let Some(a) = &att {
        sqlx::query(
            "UPDATE public.attachments SET media_entry_id = $2, updated_at = $3
             WHERE id = $1 AND media_entry_id IS DISTINCT FROM $2",
        )
        .bind(a.id)
        .bind(media_id)
        .bind(env.now())
        .execute(env.pool)
        .await?;
    }
    let user = att.as_ref().and_then(|a| a.user_id);
    let context = att.as_ref().and_then(|a| a.context_type.as_deref());
    let context_id = att.as_ref().and_then(|a| a.context_id);
    let attachment = att.as_ref().map(|a| a.id);
    let title = row.first().filter(|s| !s.is_empty()).map(String::as_str);

    let old: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.media_objects WHERE media_id = $1 ORDER BY id LIMIT 1",
    )
    .bind(media_id)
    .fetch_optional(env.pool)
    .await?;
    if let Some(id) = old {
        sqlx::query(
            "UPDATE public.media_objects
             SET root_account_id = COALESCE(root_account_id, $2),
                 title = COALESCE(title, $3),
                 user_id = COALESCE(user_id, $4),
                 context_type = COALESCE($5, context_type, 'Account'),
                 context_id = COALESCE($6, context_id, $2),
                 attachment_id = COALESCE($7, attachment_id),
                 updated_at = $8
             WHERE id = $1",
        )
        .bind(id)
        .bind(root)
        .bind(title)
        .bind(user)
        .bind(context)
        .bind(context_id)
        .bind(attachment)
        .bind(env.now())
        .execute(env.pool)
        .await?;
        return Ok(());
    }

    let mut tx = env.pool.begin().await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO public.media_objects
         (media_id, title, workflow_state, user_id, context_type, context_id, root_account_id, attachment_id, created_at, updated_at)
         VALUES ($1, $2, 'active', $3, $4, $5, $6, $7, $8, $8)
         RETURNING id",
    )
    .bind(media_id)
    .bind(title)
    .bind(user)
    .bind(context.or(Some("Account")))
    .bind(context_id.or(Some(root)))
    .bind(root)
    .bind(attachment)
    .bind(env.now())
    .fetch_one(&mut *tx)
    .await?;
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

pub(super) async fn add_media_files(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(cfg) = kaltura_config(env.pool)
        .await
        .map_err(|e| JobError::new(format!("kaltura_config: {e:?}")))?
    else {
        return Ok(());
    };

    // Progress::Work prepends Progress as arg 0 when invoked via progress.process_job
    let (att_arg, wait_arg) = match call.args.first() {
        Some(R::ActiveRecord { class, .. }) if class == "Progress" => {
            (call.args.get(1), call.args.get(2))
        }
        _ => (call.args.first(), call.args.get(1)),
    };
    let Some(att_arg) = att_arg else {
        return Ok(());
    };
    let wait_for_completion = matches!(wait_arg, Some(R::Bool(true)));
    let raw_ids = collect_attachment_ids(att_arg)?;
    if raw_ids.is_empty() {
        return Ok(());
    }

    let mut media_att_ids = Vec::new();
    let mut csv_lines = Vec::new();
    let mut root_account_id: Option<i64> = None;

    for aid in raw_ids {
        let Some(att) = files_store::attachment_by_id(env.pool, aid).await? else {
            continue;
        };
        if let Some(mid) = att.media_entry_id.as_deref() {
            if mid != "maybe"
                && store::find_media_object_by_media_id(env.pool, mid)
                    .await?
                    .is_some()
            {
                continue;
            }
        }
        if root_account_id.is_none() {
            root_account_id = att.root_account_id;
        }
        media_att_ids.push(att.id);

        let root_uuid: Option<String> = if let Some(rid) = att.root_account_id {
            sqlx::query_scalar("SELECT uuid FROM public.accounts WHERE id = $1")
                .bind(rid)
                .fetch_optional(env.pool)
                .await?
                .flatten()
        } else {
            None
        };
        let user_uuid: Option<String> = if let Some(uid) = att.user_id {
            sqlx::query_scalar("SELECT uuid FROM public.users WHERE id = $1")
                .bind(uid)
                .fetch_optional(env.pool)
                .await?
                .flatten()
        } else {
            None
        };
        let ctx_code = format!(
            "{}_{}",
            snake_case(att.context_type.as_deref().unwrap_or("")),
            att.context_id.unwrap_or(0)
        );
        let partner_data = {
            let mut ser = form_urlencoded::Serializer::new(String::new());
            ser.append_pair("attachment_id", &att.id.to_string());
            ser.append_pair("context_code", &ctx_code);
            ser.append_pair("context_source", "file_upload");
            if let Some(ru) = root_uuid.as_deref() {
                ser.append_pair("root_account_uuid", ru);
            }
            if let Some(uu) = user_uuid.as_deref() {
                ser.append_pair("user_uuid", uu);
            }
            ser.finish()
        };

        let host = canvas_db::accounts::find(env.pool, att.root_account_id.unwrap_or(0))
            .await?
            .and_then(|_| None::<String>)
            .unwrap_or_else(|| "localhost".into());
        let verifier = att.uuid.as_deref().unwrap_or("");
        let download_url = format!("http://{host}/files/{}/download?download_frd=1&verifier={verifier}", att.id);
        let display = att.display_name.as_deref().unwrap_or("Media File").replace(',', "");
        let media_type = if att
            .content_type
            .as_deref()
            .is_some_and(|ct| ct.starts_with("video"))
        {
            "video"
        } else {
            "audio"
        };
        let row = [
            display,
            "no description".into(),
            String::new(),
            download_url,
            media_type.into(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            partner_data,
        ];
        csv_lines.push(row.iter().map(|s| csv_escape(s)).collect::<Vec<_>>().join(","));
    }

    if csv_lines.is_empty() {
        return Ok(());
    }
    let csv_body = format!("{}\n", csv_lines.join("\n"));

    let app = crate::job_handlers::app();
    let root = canvas_web_core::site_admin::default_at(app, env.now())
        .await
        .map_err(|e| JobError::new(format!("default account: {e:?}")))?;
    let ctx = Ctx::for_service(app, Clock::Frozen(env.now().and_utc()), root.clone());
    let mut client = Client::new(&ctx, &cfg).map_err(|e| JobError::new(format!("{e:?}")))?;
    drop(ctx);
    client
        .start_session(SessionType::Admin, None)
        .await
        .map_err(|e| JobError::new(format!("kaltura session: {e:?}")))?;

    let ks = client.ks.clone().unwrap_or_default();
    let boundary = "----CanvasRustKalturaBulkBoundary7MA4YWxkTrZu0gW";
    let multipart = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"ks\"\r\n\r\n{ks}\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"conversionProfileId\"\r\n\r\n-1\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"csvFileData\"; filename=\"bulk_data.csv\"\r\nContent-Transfer-Encoding: binary\r\nContent-Type: text/csv\r\n\r\n{csv_body}\r\n\
         --{boundary}--\r\n"
    );
    let url = format!("{}{}/?service=bulkUpload&action=add", client.base(), client.endpoint);
    let ct_hdr = format!("multipart/form-data; boundary={boundary}");
    let res = canvas_http::post_with_headers(
        &url,
        &[("Content-Type", ct_hdr.as_str())],
        multipart.as_bytes(),
    )
    .await
    .map_err(|e| JobError::new(format!("kaltura bulkUpload POST: {e:?}")))?;

    let xml = kaltura::first_result(&res.body)
        .ok_or_else(|| JobError::new("Failed to get bulkUpload result from Kaltura"))?;
    let node = kaltura::node_to_hash(&xml);
    let Some(log_url) = kaltura::get(&node, "logFileUrl").map(str::to_string) else {
        return Err(JobError::new(format!("kaltura bulkUpload failed: {xml}")));
    };
    let bulk_id = kaltura::get(&node, "id").unwrap_or("").to_string();

    let mut log_res = canvas_http::get(&log_url, 5, env.local)
        .await
        .map_err(|e| JobError::new(format!("kaltura logFileUrl: {e:?}")))?;
    let mut rows = parse_csv_log(
        std::str::from_utf8(&log_res.body)
            .map_err(|_| JobError::new("invalid bulk upload log utf8"))?,
    )?;
    let mut ready = !rows.is_empty() && rows[0].first().map(String::as_str) != Some("Log file is not ready");

    if !ready && wait_for_completion {
        let timeout_secs: i64 = canvas_db::settings::get(env.pool, "media_bulk_upload_timeout")
            .await?
            .and_then(|s| s.parse().ok())
            .unwrap_or(1800);
        let started = std::time::Instant::now();
        while !ready {
            if started.elapsed().as_secs() as i64 > timeout_secs {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            if let Some(poll_xml) = client
                .get_request(
                    "bulkUpload",
                    "get",
                    &[("ks", client.ks.clone()), ("id", Some(bulk_id.clone()))],
                )
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?
            {
                let pnode = kaltura::node_to_hash(&poll_xml);
                if let Some(lurl) = kaltura::get(&pnode, "logFileUrl") {
                    log_res = canvas_http::get(lurl, 5, env.local)
                        .await
                        .map_err(|e| JobError::new(format!("kaltura log poll: {e:?}")))?;
                    rows = parse_csv_log(
                        std::str::from_utf8(&log_res.body)
                            .map_err(|_| JobError::new("invalid bulk upload log utf8"))?,
                    )?;
                    ready = !rows.is_empty()
                        && rows[0].first().map(String::as_str) != Some("Log file is not ready");
                }
            }
        }
    }

    let eff_root = root_account_id.unwrap_or(root.id);
    if ready {
        for row in &rows {
            import_row(env, call, eff_root, row).await?;
        }
    } else {
        let job = RubyJob::PerformableMethod(
            PerformableMethod::on_class("MediaObject", "refresh_media_files")
                .args(vec![
                    R::Str(bulk_id),
                    R::Array(media_att_ids.into_iter().map(R::Int).collect()),
                    R::Int(eff_root),
                ])
                .sender(if env.local {
                    Sender::Other
                } else {
                    Sender::Bypass
                }),
        );
        let opts = RubyOptions {
            priority: priority::LOW,
            run_at: Some(env.now() + TimeDelta::minutes(1)),
            shard_id: call.shard_id,
            ..Default::default()
        };
        let mut conn = env.pool.acquire().await?;
        ruby::enqueue(&mut conn, &job, &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("queue refresh_media_files: {e:?}")))?;
    }
    Ok(())
}
