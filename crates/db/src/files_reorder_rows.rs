//! Rows for `files#reorder`: `acts_as_list`'s `update_order` on a folder's
//! sub folders and files, and the folder's `subcontent`.

use sqlx::PgPool;

/// `folder.active_sub_folders.exists?`
pub async fn has_active_sub_folders(pool: &PgPool, folder_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.folders WHERE parent_folder_id = $1 AND workflow_state <> 'deleted')")
        .bind(folder_id)
        .fetch_one(pool)
        .await
}

/// `folder.file_attachments.first` exists.
pub async fn has_file_attachments(pool: &PgPool, folder_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.attachments WHERE folder_id = $1)")
        .bind(folder_id)
        .fetch_one(pool)
        .await
}

/// `ActiveRecord::Acts::List#update_order(ids)` for `attachments` scoped by
/// `folder_id`: the same `pluck` (no ORDER BY) and the same `CASE` update.
pub async fn attachments_update_order(pool: &PgPool, folder_id: i64, raw_ids: &[String]) -> Result<(), sqlx::Error> {
    let mut done: Vec<i64> = Vec::new();
    let mut updates: Vec<String> = Vec::new();
    for raw in raw_ids {
        let id = ruby_to_i(raw);
        if id <= 0 || done.contains(&id) {
            continue;
        }
        done.push(id);
        updates.push(format!("WHEN \"id\"={id} THEN {}", done.len()));
    }
    if updates.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    let moving: Vec<Option<i32>> =
        sqlx::query_scalar("SELECT \"attachments\".\"position\" FROM \"attachments\" WHERE \"attachments\".\"folder_id\" = $1 AND \"attachments\".\"id\" = ANY($2)")
            .bind(folder_id)
            .bind(&done)
            .fetch_all(&mut *tx)
            .await?;
    let n = moving.len();
    for (index, position) in moving.iter().enumerate() {
        let Some(position) = position else { continue };
        updates.push(format!("WHEN position<={position} THEN position+{}", n - index));
    }
    sqlx::query(&format!(
        "UPDATE \"attachments\" SET position=CASE {} ELSE position END WHERE \"attachments\".\"folder_id\" = $1",
        updates.join(" ")
    ))
    .bind(folder_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// `folder.active_file_attachments` ids, in the order Postgres returns them.
pub async fn active_file_attachment_ids(pool: &PgPool, folder_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT \"attachments\".\"id\" FROM \"attachments\" WHERE \"attachments\".\"folder_id\" = $1 AND (attachments.file_state<>'deleted')")
        .bind(folder_id)
        .fetch_all(pool)
        .await
}

/// Ruby's `String#to_i`: leading whitespace, an optional sign, then digits.
fn ruby_to_i(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '_').filter(|c| *c != '_').collect();
    let v: i64 = digits.parse().unwrap_or(0);
    if neg { -v } else { v }
}
