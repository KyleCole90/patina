//! Download submissions are delayed. Canvas creates the deleted,
//! unattached Attachment even when the score fails validation.
use canvas_db::files_store as files;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R};
use super::{Fallback, ServiceCall};
use crate::file_store;

pub(super) async fn create(
    call: &ServiceCall,
    root: i64,
    user: i64,
    name: &str,
) -> Result<i64, Fallback> {
    let now = call.now_naive();
    let pool = &call.pool;
    let folder = files::get_or_create_unfiled_folder(pool, "User", user, 0, now)
        .await.map_err(Fallback::after_write)?;
    let root = call.domain_root_account_id.unwrap_or(root);
    let att = files::precreate_attachment(pool, &files::NewAttachment {
        context_type: "User",
        context_id: user,
        root_account_id: root,
        folder_id: Some(folder.id),
        user_id: Some(user),
        filename: &file_store::sanitize_filename(name),
        display_name: &file_store::truncate_filename(name, 255),
        content_type: file_store::mimetype(name),
        uuid: &file_store::generate_uuid(),
        locked: false,
        file_state: "deleted",
        workflow_state: "unattached",
        category: "uncategorized",
        namespace: Some(&format!("account_{root}")),
        size: None,
        md5: None,
        now,
    }, true).await.map_err(Fallback::after_write)?;
    Ok(att.id)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn enqueue(
    call: &ServiceCall,
    link: &str,
    id: i64,
    tool: i64,
    assignment: i64,
    user: i64,
    grade: Option<&str>,
    raw: Option<f64>,
    submitted_at: crate::time_parse::WideTime,
) -> Result<(), Fallback> {
    let attachment = R::ActiveRecord { class: "Attachment".into(), id };
    let mut fields = vec![
        (R::Symbol("attachments".into()), R::Array(vec![attachment.clone()])),
        (R::Symbol("submission_type".into()), R::Str("online_upload".into())),
    ];
    if let Some(grade) = grade {
        let value = raw.map(R::Float).unwrap_or_else(|| R::Str(grade.into()));
        fields.push((R::Symbol("grade".into()), value));
        fields.push((R::Symbol("grader_id".into()), R::Int(-tool)));
    }
    fields.push((R::Symbol("submitted_at".into()), crate::routes::quizzes::common::wide_time_with_zone_in(&crate::routes::calendar::tz::CalTz::utc(), submitted_at)?.into()));
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("BasicLTI::BasicOutcomes::LtiResponse", "fetch_attachment_and_save_submission")
            .sender(if call.app.test_mode { ruby::Sender::Other } else { ruby::Sender::Bypass })
            .args(vec![
                R::Str(link.into()), attachment, R::Hash(fields),
                R::ActiveRecord { class: "Assignment".into(), id: assignment },
                R::ActiveRecord { class: "User".into(), id: user },
            ]),
    );
    let shard = call.default_shard().await.map_err(Fallback::after_write)?;
    let options = RubyOptions {
        priority: priority::HIGH,
        strand: Strand::N("file_download".into(), file_store::clone_url_strand_suffix(link)),
        shard_id: ruby::shard_id_from_default(shard),
        ..RubyOptions::default()
    };
    let mut conn = call.pool.acquire().await.map_err(Fallback::after_write)?;
    ruby::enqueue(&mut conn, &job, &options, call.now_naive()).await.map_err(Fallback::after_write)?;
    Ok(())
}
