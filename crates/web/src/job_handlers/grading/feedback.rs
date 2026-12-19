//! Assignment#generate_comments_from_files. Archive paths never become disk paths.
use super::{Call, Env, JobError, R, bulk};
use canvas_core::yaml::{self, Value as Y};
use canvas_db::{assignments_store, files_store as files, submissions_grading as grades};
use canvas_jobs::progress;
use canvas_web_core::file_store;
use canvas_web_grading::routes::gradebook::grading_scope;
use std::{io::Read, path::Path};

fn failure(e: impl std::fmt::Display) -> JobError {
    JobError::new(e.to_string())
}

struct Feedback {
    name: String,
    display: String,
    index: usize,
}

async fn identify(
    env: &Env<'_>,
    assignment: i64,
    name: &str,
) -> Result<Option<(i64, String)>, JobError> {
    if name.starts_with("._")
        || name
            .rsplit('_')
            .next()
            .is_some_and(|s| s.starts_with("link"))
    {
        return Ok(None);
    }
    let mut parts = name.split('_').filter(|p| *p != "LATE");
    let (uid, anon, att) = if parts.clone().next() == Some("anon") {
        parts.next();
        (None, parts.next(), parts.next())
    } else {
        let mut digits = parts.filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        (
            digits.next().and_then(|n| n.parse::<i64>().ok()),
            None,
            digits.next(),
        )
    };
    let Some(id) = att.and_then(|n| n.parse::<i64>().ok()) else {
        return Ok(None);
    };
    let Some((sub, user)) = sqlx::query_as::<_, (i64, i64)>(
        "SELECT id,user_id FROM submissions WHERE assignment_id=$1 AND workflow_state<>'deleted'
         AND (user_id=$2 OR anonymous_id=$3) ORDER BY id LIMIT 1",
    )
    .bind(assignment)
    .bind(uid)
    .bind(anon)
    .fetch_optional(env.pool)
    .await?
    else {
        return Ok(None);
    };
    if !files::submission_includes_attachment(env.pool, sub, id).await? {
        return Ok(None);
    }
    let display: Option<String> = sqlx::query_scalar(
        "SELECT display_name FROM attachments WHERE id=$1 AND file_state<>'deleted'",
    )
    .bind(id)
    .fetch_optional(env.pool)
    .await?;
    Ok(display.map(|d| (user, d)))
}

async fn attach(
    env: &Env<'_>,
    a: &grades::GradingAssignmentRow,
    store: &file_store::LocalStore,
    item: &Feedback,
    data: &[u8],
) -> Result<(i64, Y), JobError> {
    let name = file_store::sanitize_filename(&item.name);
    let now = env.now();
    let mime = file_store::mimetype(&name);
    let att_root = crate::job_handlers::attachment_root(env.pool, a.root_account_id).await?;
    let att = files::insert_attachment_at_position(
        env.pool,
        &files::NewAttachment {
            context_type: "Assignment",
            context_id: a.id,
            root_account_id: att_root,
            folder_id: None,
            user_id: None,
            filename: &name,
            display_name: &item.display,
            content_type: mime,
            uuid: &file_store::generate_uuid(),
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&format!("account_{att_root}")),
            size: Some(data.len() as i64),
            md5: Some(&file_store::md5_hex(data)),
            now,
        },
        None,
    )
    .await?;
    if let Err(e) = store.write(att.id, &name, data) {
        sqlx::query("DELETE FROM attachments WHERE id=$1")
            .bind(att.id)
            .execute(env.pool)
            .await?;
        return Err(failure(e));
    }
    if mime.starts_with("text/") {
        let shard = env.current_shard_id().await?;
        let mut tx = env.pool.begin().await?;
        file_store::enqueue_infer_encoding(&mut tx, att.id, shard, now)
            .await
            .map_err(|e| failure(e.0))?;
        tx.commit().await?;
    }
    Ok((
        att.id,
        Y::Hash(vec![
            (
                Y::Symbol("display_name".into()),
                Y::Str(item.display.clone()),
            ),
            (Y::Symbol("filename".into()), Y::Str(name)),
            (Y::Symbol("id".into()), Y::Int(att.id)),
        ]),
    ))
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let (
        R::ActiveRecord { id: aid, .. },
        [
            R::ActiveRecord { id: p, .. },
            R::ActiveRecord { id: file, .. },
            R::ActiveRecord { id: teacher, .. },
            _,
        ],
    ) = (&call.receiver, call.args.as_slice())
    else {
        return Err(failure("Invalid feedback archive arguments"));
    };
    let pool = env.pool;
    let a = grades::load_grading_assignment(pool, *aid)
        .await?
        .ok_or_else(|| JobError::not_found("Assignment"))?;
    let scope = grading_scope(super::super::app(), env, a.context_id, *teacher, true).await?;
    let manual = assignments_store::assignment_post_manually(pool, a.context_id, *aid).await?;
    let att = files::attachment_by_id(pool, *file)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;
    let (id, name) = file_store::resolve_storage_location(pool, &att)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;
    if Path::new(&name).file_name().and_then(|s| s.to_str()) != Some(&name) {
        return Err(failure("Invalid archive filename"));
    }
    let store = file_store::LocalStore::from_env(env.local).map_err(|e| failure(e.0))?;
    let mut zip =
        zip::ZipArchive::new(std::fs::File::open(store.full_filename(id, &name)).map_err(failure)?)
            .map_err(failure)?;
    let mut ignored = Vec::new();
    let mut comments = Vec::new();
    let mut batches: Vec<(i64, Vec<Feedback>)> = Vec::new();
    let tmp = std::env::temp_dir().join(format!("d{}", file_store::generate_uuid()));
    for index in 0..zip.len() {
        let name = {
            let entry = zip.by_index(index).map_err(failure)?;
            if entry.is_dir() {
                continue;
            }
            let Some(path) = entry.enclosed_name() else {
                continue;
            };
            let Some(base) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            base.to_owned()
        };
        let Some((uid, display)) = identify(env, *aid, &name).await? else {
            ignored.push(Y::Str(tmp.join(name).display().to_string()));
            continue;
        };
        let item = Feedback {
            name,
            display,
            index,
        };
        if let Some((_, batch)) = batches.iter_mut().find(|(u, _)| *u == uid) {
            batch.push(item)
        } else {
            batches.push((uid, vec![item]))
        }
    }
    for (uid, items) in batches {
        let mut ids = Vec::new();
        let mut attachments = Vec::new();
        for item in items {
            let mut data = Vec::new();
            let max = 512 * 1024 * 1024;
            zip.by_index(item.index)
                .map_err(failure)?
                .take(max + 1)
                .read_to_end(&mut data)
                .map_err(failure)?;
            if data.len() as u64 > max {
                return Err(failure("Feedback file too large"));
            }
            let (id, attr) = attach(env, &a, &store, &item, &data).await?;
            ids.push(id.to_string());
            attachments.push(attr);
        }
        let body = if ids.len() == 1 {
            "See attached file"
        } else {
            "See attached files"
        };
        let row = R::Hash(vec![
            (R::Symbol("text_comment".into()), R::Str(body.into())),
            (R::Symbol("group_comment".into()), R::Bool(true)),
        ]);
        let results =
            bulk::comment(env, &scope, &a, uid, *teacher, manual, &row, Some(ids)).await?;
        for (cid, student, anonymous) in results {
            let user_name: String = sqlx::query_scalar("SELECT name FROM users WHERE id=$1")
                .bind(student)
                .fetch_one(pool)
                .await?;
            comments.push(Y::Hash(vec![
                (
                    Y::Symbol("attachments".into()),
                    Y::Array(attachments.clone()),
                ),
                (Y::Symbol("id".into()), Y::Int(cid)),
                (
                    Y::Symbol("submission".into()),
                    Y::Hash(vec![
                        (Y::Symbol("user_id".into()), Y::Int(student)),
                        (Y::Symbol("user_name".into()), Y::Str(user_name)),
                        (
                            Y::Symbol("anonymous_id".into()),
                            anonymous.map_or(Y::Nil, Y::Str),
                        ),
                    ]),
                ),
            ]))
        }
    }
    let result = yaml::encode(&Y::Hash(vec![
        (Y::Symbol("comments".into()), Y::Array(comments)),
        (Y::Symbol("ignored_files".into()), Y::Array(ignored)),
    ]));
    let mut conn = pool.acquire().await?;
    progress::set_results(&mut conn, *p, &result, env.now()).await?;
    drop(conn);
    files::soft_delete_attachment(pool, *file, env.now()).await?;
    Ok(())
}
