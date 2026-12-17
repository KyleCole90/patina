use super::{
    Call, Env, JobError, PerformableMethod, R, RubyJob, RubyOptions, api, instant, job_error,
    record, ruby, service_call, text, yaml,
};
use canvas_db::comm_channels_extra::{self as channels, BulkFilter, BulkKind};
use canvas_jobs::{queue::OnConflict, ruby::Sender};

pub(super) async fn reset(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::Object { ivars, .. } = &call.receiver else {
        return Err(JobError::new("expected ResetBounceCounts"));
    };
    let get = |key: &str| {
        ivars
            .iter()
            .find(|(k, _)| text(k) == Some(key))
            .map(|(_, v)| v)
            .unwrap_or(&R::Nil)
    };
    let account_id = record(get("account"), "Account")?;
    let service = service_call(env, account_id).await?;
    let date = |key: &str| match get(key) {
        R::Nil => Ok(None),
        v => instant(&api::raised::yaml(&yaml::encode_ruby(v)).map_err(job_error)?)
            .map(|dt| Some(dt.into())),
    };
    let pattern = text(get("pattern")).map(|pat| pat.replace('*', "%"));
    let filters = BulkFilter {
        account_id,
        kind: BulkKind::Bounced,
        after: date("after")?,
        before: date("before")?,
        pattern: pattern.as_deref(),
        path_type: text(get("path_type")),
        with_invalid_paths: !matches!(get("with_invalid_paths"), R::Nil | R::Bool(false)),
        desc: text(get("order")) == Some("desc"),
        limit: 1000,
    };
    for channel in channels::query_bulk_channels(env.pool, &filters).await? {
        let updated =
            channels::reset_comm_channel_bounce_count(env.pool, channel.id, env.now()).await?;
        canvas_web_auth::routes::auth::update_bouncing_message(&service, &updated)
            .await
            .map_err(job_error)?;
    }
    Ok(())
}

pub(super) async fn alert(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = record(&call.receiver, "AccountNotification")?;
    let start: chrono::NaiveDateTime =
        sqlx::query_scalar("SELECT start_at FROM account_notifications WHERE id=$1")
            .bind(id)
            .fetch_optional(env.pool)
            .await?
            .ok_or_else(|| JobError::not_found("AccountNotification"))?;
    let now = env.now();
    if start <= now {
        let mut conn = env.pool.acquire().await?;
        return Ok(
            canvas_db::accounts_ext_rows::insert_announcement_alerts(&mut conn, id, now).await?,
        );
    }
    let global = canvas_web_core::routes::speedgrader::common::global_id(env.pool, id)
        .await
        .map_err(job_error)?;
    let opts = RubyOptions {
        shard_id: call.shard_id,
        run_at: Some(start),
        singleton: Some(format!("create_notification_alert:{global}")),
        on_conflict: Some(OnConflict::Overwrite),
        ..Default::default()
    };
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("AccountNotification", id, "create_alert").sender(
            if env.local {
                Sender::SelfObject
            } else {
                Sender::Bypass
            },
        ),
    );
    let mut conn = env.pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(|e| JobError::new(format!("queue announcement alert: {e:?}")))?;
    Ok(())
}

// The OTP has already been generated and translated by the caller. The
// delayed gateway job only delivers the temporary mail to the current path.
pub(super) async fn sms(env: &Env<'_>, id: i64, message: &str) -> Result<(), JobError> {
    use canvas_web_core::routes::auth::otp_mail::{self, Mail};
    let to = sqlx::query_scalar("SELECT path FROM communication_channels WHERE id=$1")
        .bind(id)
        .fetch_optional(env.pool)
        .await?
        .ok_or_else(|| JobError::not_found("CommunicationChannel"))?;
    let account = canvas_web_core::site_admin::default_at(super::super::app(), env.now())
        .await
        .map_err(job_error)?;
    let call = service_call(env, account.id).await?;
    let mail = Mail {
        to,
        subject: "Create message".into(),
        text: message.into(),
        html: None,
        auto_generated: false,
    };
    otp_mail::deliver(&call.ctx, mail).await.map_err(job_error)
}

fn upload_message(
    call: &Call,
) -> Result<(canvas_web_core::routes::auth::otp_mail::Mail, String), JobError> {
    let Some(R::Object { class, ivars }) = call.field("message") else {
        return Err(JobError::new("missing upload failure email"));
    };
    if class != "OpenStruct" {
        return Err(JobError::new("invalid upload failure email"));
    }
    let get = |key: &str| {
        ivars
            .iter()
            .find(|(k, _)| text(k) == Some(key))
            .and_then(|(_, v)| text(v))
            .ok_or_else(|| JobError::new(format!("missing email {key}")))
    };
    let to = match ivars.iter().find(|(k, _)| text(k) == Some("to")) {
        Some((_, R::Nil)) => "",
        _ => get("to")?,
    };
    let from = get("from_name")?;
    if to.contains(['\r', '\n']) || from.contains(['\r', '\n']) {
        return Err(JobError::new("invalid email address"));
    }
    Ok((
        canvas_web_core::routes::auth::otp_mail::Mail {
            to: to.into(),
            subject: get("subject")?.replace(['\r', '\n'], " "),
            text: get("body")?.into(),
            html: None,
            auto_generated: false,
        },
        from.into(),
    ))
}

/// `Mailer.deliver(Mailer.create_message(message))`. A student without
/// an email address has a nil `to`, and Mail raises on the blank envelope.
pub(super) async fn upload_failed(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let (mail, name) = upload_message(call)?;
    let account = canvas_web_core::site_admin::default_at(super::super::app(), env.now())
        .await
        .map_err(job_error)?;
    let service = service_call(env, account.id).await?;
    canvas_web_core::routes::auth::otp_mail::deliver_from(&service.ctx, mail, Some(&name))
        .await
        .map_err(super::dispatch::delivery_error)
}

#[test]
fn upload_failure_preserves_open_struct_fields() {
    let handler = "--- !ruby/struct:Services::SubmitHomeworkService::EmailWorker
message: !ruby/object:OpenStruct
  from_name: notifications@instructure.com
  subject: 'Submission upload failed: Essay'
  to: student@example.invalid
  body: Your file, Paper.pdf, failed to upload to your Canvas assignment, Essay. Please
    re-submit to the assignment or contact your instructor if you are no longer able
    to do so.
";
    let call = Call::parse(
        1,
        None,
        "Services::SubmitHomeworkService::EmailWorker#perform",
        handler,
    )
    .unwrap();
    let (mail, name) = upload_message(&call).unwrap();
    assert_eq!(name, "notifications@instructure.com");
    assert_eq!(mail.to, "student@example.invalid");
    assert_eq!(mail.subject, "Submission upload failed: Essay");
    assert!(mail.text.contains("Please re-submit"));
    assert!(!mail.auto_generated);
}

#[test]
fn upload_failure_without_an_email_keeps_a_blank_recipient() {
    let handler = "--- !ruby/struct:Services::SubmitHomeworkService::EmailWorker
message: !ruby/object:OpenStruct
  from_name: notifications@instructure.com
  subject: 'Submission upload failed: Essay'
  to:
  body: Your file failed to upload.
";
    let call = Call::parse(1, None, "Services::SubmitHomeworkService::EmailWorker#perform", handler).unwrap();
    let (mail, _) = upload_message(&call).unwrap();
    assert_eq!(mail.to, "");
}
