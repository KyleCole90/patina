//! UserMerge schedules Attachment.migrate_attachments with two User records.
use super::{Env, JobError};
use canvas_db::files_store;

#[derive(sqlx::FromRow)]
struct File {
    id: i64,
    name: String,
    path: String,
    md5: Option<String>,
    submission_context_code: Option<String>,
}

async fn files(env: &Env<'_>, user: i64) -> Result<Vec<File>, JobError> {
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT FROM users WHERE id = $1)")
        .bind(user)
        .fetch_one(env.pool)
        .await?
    {
        return Err(JobError::not_found("User"));
    }
    Ok(sqlx::query_as(
        "SELECT a.id, a.display_name AS name, COALESCE(f.full_name, 'my files') AS path, a.md5, f.submission_context_code
         FROM attachments a LEFT JOIN folders f ON f.id = a.folder_id
         WHERE a.context_type = 'User' AND a.context_id = $1 AND a.file_state <> 'deleted'")
        .bind(user).fetch_all(env.pool).await?)
}

pub(super) async fn migrate(env: &Env<'_>, from: i64, to: i64) -> Result<(), JobError> {
    let sources = files(env, from).await?;
    // Match against the original destination list, even after a move.
    let existing = files(env, to).await?;
    // save_without_broadcasting! still runs Attachment#set_root_account.
    let root = canvas_db::accounts::special(env.pool, "default").await?.map(|a| a.id);
    for file in sources {
        let path = format!("{}/{}", file.path, file.name).to_lowercase();
        let decoded = canvas_core::cookie::rack_unescape(&path.replace('+', "%2B")).map(|s| s.to_lowercase());
        let matched = existing.iter().find(|other| {
            let candidate = format!("{}/{}", other.path, other.name).to_lowercase();
            candidate == path || Some(candidate.as_str()) == decoded.as_deref()
        });
        if matched
            .and_then(|other| other.md5.as_ref())
            .is_some_and(|hash| Some(hash) == file.md5.as_ref())
        {
            continue;
        }
        let folder = if let Some(code) = &file.submission_context_code {
            let course = code
                .strip_prefix("course_")
                .and_then(|s| s.parse::<i64>().ok())
                .ok_or_else(|| JobError::new("Invalid submission folder context"))?;
            let name: String = sqlx::query_scalar("SELECT name FROM courses WHERE id = $1")
                .bind(course)
                .fetch_one(env.pool)
                .await?;
            canvas_db::submissions_rows::ensure_user_submissions_folder(env.pool, to, course, &name, 0, env.now())
                .await?
                .ok_or_else(|| JobError::not_found("Folder"))?
        } else {
            files_store::assert_user_file_path(env.pool, to, &file.path, env.now())
                .await?
                .id
        };
        let name = if matched.is_some() {
            let names = files_store::active_display_names_in_folder(env.pool, folder, file.id).await?;
            files_store::make_unique_filename(&file.name, &names, 1)
        } else {
            file.name
        };
        sqlx::query(
            "UPDATE attachments SET user_id = $2, context_id = $2, folder_id = $3, display_name = $4, updated_at = $5,
             root_account_id = COALESCE(root_account_id, $7)
             WHERE id = $1 AND context_type = 'User' AND context_id = $6",
        )
        .bind(file.id)
        .bind(to)
        .bind(folder)
        .bind(name)
        .bind(env.now())
        .bind(from)
        .bind(root)
        .execute(env.pool)
        .await?;
    }
    Ok(())
}
