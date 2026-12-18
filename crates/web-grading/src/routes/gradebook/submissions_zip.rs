//! `POST /courses/{course_id}/gradebook/submissions_upload/{assignment_id}`
//! (`GradebooksController#submissions_zip_upload`).

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::RubyValue;
use canvas_db::files_store::{self as fdb, NewAttachment};
use canvas_db::gradebook_rows as db;
use canvas_jobs::ruby;
use canvas_policy::facts::Settings;

use super::{Perms, parse_id};
use crate::api::{Call, Fallback};
use crate::file_store::{self, LocalStore};
use crate::AppState;

const MAX_BODY: usize = usize::MAX;

pub async fn submissions_zip_upload(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    super::uploads::serve_upload(app, req, MAX_BODY, move |call, _, file| async move {
        upload(&call, file.as_ref(), &course_id, &assignment_id).await
    }).await
}

async fn upload(call: &Call, file: Option<&file_store::UploadedFile>, raw_course: &str, raw_asg: &str) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(course_id) = parse_id(raw_course) else {
        return Err(Fallback::NOT_FOUND);
    };
    let Some(course) = db::find_course_by_id(pool, course_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if course.workflow_state == "deleted" {
        return Err(Fallback::NOT_FOUND);
    }
    let at = crate::page::error_pages::ErrorAt::new("Course", course_id, Some("grades"));
    let me = call.ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?.user.id;
    let mut perms = Perms::load(call, &course).await?;
    if !perms.grants_course(course.id, Some(me), "manage_grades").await? {
        return Err(Fallback::unauthorized_at(at));
    }
    let Some(asg_id) = parse_id(raw_asg) else {
        return Err(Fallback::not_found_at(at));
    };
    let Some(asg) = canvas_db::speedgrader_rows::assignment_by_id(pool, asg_id).await? else {
        return Err(Fallback::not_found_at(at));
    };
    if asg.context_type != "Course" || asg.context_id != course.id || asg.workflow_state == "deleted" {
        return Err(Fallback::not_found_at(at));
    }
    let (course_raw, root_raw) = db::course_and_root_settings(pool, course.id)
        .await?
        .unwrap_or((None, None));
    let cs = Settings::parse(course_raw.as_deref());
    let large = match cs.get("large_roster") {
        Some(_) => cs.truthy("large_roster"),
        None => Settings::parse(root_raw.as_deref()).truthy("large_course_rosters"),
    };
    if large {
        let loc = format!("{}/courses/{}/assignments/{}", call.origin, course.id, asg.id);
        return crate::routes::auth::session_cookie::flash_redirect(
            &call.ctx,
            &loc,
            "error",
            "This course does not allow score uploads.",
            true,
        );
    }
    let now = call.ctx.clock.now_naive();
    let root = call.ctx.domain_root_account.id;
    let shard = canvas_db::default_shard_id(pool).await?;
    // `attachment_id.present?` wins over the file; `user.attachments.find_by(id:)`.
    let has_attachment_id = call.params.get("attachment_id").is_some_and(|s| !s.trim().is_empty());
    if let Some(raw_id) = call.params.get("attachment_id").filter(|s| !s.trim().is_empty()) {
        let own = match raw_id.trim().parse::<i64>() {
            Ok(id) => fdb::attachment_by_id(pool, id).await?.filter(|a| a.context_type.as_deref() == Some("User") && a.context_id == Some(me)),
            Err(_) => None,
        };
        if let Some(att) = own {
            let mut tx = canvas_db::shards::begin_write(pool).await?;
            let progress = canvas_jobs::progress::create(&mut tx, "submissions_reupload", "Assignment", asg.id, Some(me), now).await?;
            tx.commit().await?;
            enqueue(pool, &progress, asg.id, att.id, me, shard, now).await?;
            return Ok(done(call, course.id, asg.id));
        }
    }
    // write-safety-reset: the attachment_id branch above returns when found
    let Some(file) = file.filter(|f| f.field_name == "submissions_zip") else {
        if has_attachment_id {
            // `valid_zip_upload_params?` passed, but `user.attachments.find_by` missed and
            // `user.attachments.create!(uploaded_data: nil)` raises `RecordInvalid`.
            return Err(Fallback::raised(
                "ActiveRecord::RecordInvalid",
                "Validation failed: Filename can't be blank".into(),
            ));
        }
        let loc = format!("{}/courses/{}/assignments/{}", call.origin, course.id, asg.id);
        return crate::routes::auth::session_cookie::flash_redirect(
            &call.ctx,
            &loc,
            "error",
            "Could not find file to upload.",
            true,
        );
    };

    // `generate_comments_from_files_later`: Progress, `user.attachments.create!(uploaded_data:)`
    let Some(raw_name) = file.filename.clone().filter(|s| !s.is_empty()) else {
        return Err(Fallback::raised(
            "ActiveRecord::RecordInvalid",
            "Validation failed: Filename can't be blank".into(),
        ));
    };
    let content_type = file
        .content_type
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| file_store::mimetype(&raw_name).to_string());
    let store = LocalStore::from_env(call.ctx.app.test_mode)?;
    let mut tx = canvas_db::shards::begin_write(pool).await?;
    let progress = canvas_jobs::progress::create(&mut tx, "submissions_reupload", "Assignment", asg.id, Some(me), now).await?;
    tx.commit().await?;
    let folder = fdb::get_or_create_unfiled_folder(pool, "User", me, root, now).await?;
    let sanitized = file_store::sanitize_filename(&raw_name);
    let uuid = file_store::generate_uuid();
    let md5 = file_store::md5_hex(&file.bytes);
    let ns = format!("account_{root}");
    let att = fdb::insert_attachment(
        pool,
        &NewAttachment {
            context_type: "User",
            context_id: me,
            root_account_id: root,
            folder_id: Some(folder.id),
            user_id: None,
            filename: &sanitized,
            display_name: &raw_name,
            content_type: &content_type,
            uuid: &uuid,
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&ns),
            size: Some(file.bytes.len() as i64),
            md5: Some(&md5),
            now,
        },
    )
    .await?;
    store
        .write(att.id, &sanitized, &file.bytes)
        .map_err(crate::api::Fallback::after_write)?;
    enqueue(pool, &progress, asg.id, att.id, me, shard, now).await?;
    Ok(done(call, course.id, asg.id))
}

fn done(call: &Call, course_id: i64, asg_id: i64) -> Response {
    crate::redirect::found(&format!("{}/courses/{course_id}/gradebook/submissions_upload/{asg_id}", call.origin))
}

/// `progress.process_job(self, :generate_comments_from_files, {}, attachment, user, progress)`
async fn enqueue(
    pool: &canvas_db::PgPool,
    progress: &canvas_jobs::progress::Progress,
    asg_id: i64,
    att_id: i64,
    me: i64,
    shard: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let opts = ruby::progress_job_options(ruby::shard_id_from_default(shard));
    let mut conn = pool.acquire().await?;
    ruby::progress_process_job(
        &mut conn,
        progress,
        ruby::Target::ActiveRecord { class: "Assignment".into(), id: asg_id },
        "generate_comments_from_files",
        vec![
            RubyValue::ActiveRecord { class: "Attachment".into(), id: att_id },
            RubyValue::ActiveRecord { class: "User".into(), id: me },
            RubyValue::ActiveRecord { class: "Progress".into(), id: progress.id },
        ],
        vec![],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    Ok(())
}
