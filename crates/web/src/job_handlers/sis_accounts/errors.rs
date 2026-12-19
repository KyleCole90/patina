//! SisBatch#write_errors_to_file.
use super::{Call, Env, JobError, R};
use canvas_db::files_store::{NewAttachment, insert_attachment};
use canvas_web_core::{file_store, routes::courses::w16_b2_more::csv_field};

fn field(value: Option<&str>) -> String {
    match value {
        None => String::new(),
        Some("") => "\"\"".into(),
        Some(value) => csv_field(value),
    }
}

pub(super) async fn write(env: &Env<'_>, call: &Call) -> Result<i64, JobError> {
    let (R::ActiveRecord { class, id }, []) = (&call.receiver, call.args.as_slice()) else {
        return Err(JobError::new("Expected SisBatch"));
    };
    if class != "SisBatch" {
        return Err(JobError::new("Expected SisBatch"));
    }
    let account: i64 = canvas_db::sis_jobs_rows::sis_batch_account_id(env.pool, *id)
        .await?
        .ok_or_else(|| JobError::not_found("SisBatch"))?;
    let mut csv = String::from("sis_import_id,file,message,row\n");
    let mut cursor = 0i64;
    loop {
        type Row = (i64, Option<String>, Option<String>, Option<String>);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, file, message, row::text FROM sis_batch_errors
             WHERE sis_batch_id = $1 AND id > $2 ORDER BY id LIMIT 1000",
        )
        .bind(id)
        .bind(cursor)
        .fetch_all(env.pool)
        .await?;
        for (key, file, message, row) in &rows {
            cursor = *key;
            csv.push_str(&format!(
                "{id},{},{},{}\n",
                field(file.as_deref()),
                field(message.as_deref()),
                field(row.as_deref())
            ));
        }
        if rows.len() < 1000 {
            break;
        }
    }

    let store = file_store::LocalStore::from_env(super::super::app().test_mode)
        .map_err(|err| JobError::new(format!("{err:?}")))?;
    let now = env.now();
    let shard = super::import::active_shard(env, call.shard_id).await?;
    let global = super::import::global_id(shard, *id);
    // Rails sanitizes the Tempfile basename before storing it.
    let filename = format!(
        "{global}_processing_warnings_and_errors{}-{}-{}.csv",
        now.format("%Y-%m-%d%H%M%SUTC%Y%m%d"),
        std::process::id(),
        &file_store::generate_uuid()[..6].to_ascii_lowercase()
    );
    let att_root = crate::job_handlers::attachment_root(env.pool, account).await?;
    let attachment = insert_attachment(
        env.pool,
        &NewAttachment {
            context_type: "SisBatch",
            context_id: *id,
            root_account_id: att_root,
            folder_id: None,
            user_id: None,
            filename: &filename,
            display_name: &format!("sis_errors_attachment_{id}.csv"),
            content_type: "csv",
            uuid: &file_store::generate_uuid(),
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&format!("account_{}", super::import::global_id(shard, att_root))),
            size: Some(csv.len() as i64),
            md5: Some(&file_store::md5_hex(csv.as_bytes())),
            now,
        },
    )
    .await?;
    store
        .write(attachment.id, &filename, csv.as_bytes())
        .map_err(|e| JobError::new(e.to_string()))?;
    if !env.local {
        sqlx::query("UPDATE sis_batches SET errors_attachment_id = $1, updated_at = $2 WHERE id = $3")
            .bind(attachment.id)
            .bind(now)
            .bind(id)
            .execute(env.pool)
            .await?;
    }
    Ok(attachment.id)
}
