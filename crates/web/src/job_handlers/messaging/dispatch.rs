//! MessageDispatcher. Resolve the whole batch before taking a delivery claim.
//! Once delivery starts, only the failed members get individual retry jobs.
use super::{Call, Env, JobError, R, api, field, instant, job_error, record, service_call, yaml};
use canvas_core::id::GlobalId;
use canvas_policy::facts::Settings;
use canvas_web_core::{
    after_write,
    api::outgoing_mail,
    ctx::Ctx,
    routes::{
        auth::{otp_mail as mail, sns},
        speedgrader::common::global_id,
    },
};
use chrono::NaiveDateTime;
use serde_json::json;
use sqlx::FromRow;

const PUSH_TYPES: &[&str] = &[
    "Annotation Notification",
    "Annotation Teacher Notification",
    "Announcement Reply",
    "Appointment Canceled By User",
    "Appointment Deleted For User",
    "Appointment Group Deleted",
    "Appointment Group Published",
    "Appointment Group Updated",
    "Assignment Changed",
    "Assignment Created",
    "Assignment Due Date Changed",
    "Assignment Due Date Override Changed",
    "Assignment Unmuted",
    "Collaboration Invitation",
    "Conversation Message",
    "Discussion Mention",
    "Reported Reply",
    "Event Date Changed",
    "New Announcement",
    "New Event Created",
    "Peer Review Invitation",
    "Quiz Regrade Finished",
    "Rubric Assessment Submission Reminder",
    "Submission Comment",
    "Submission Comment For Teacher",
    "Submission Grade Changed",
    "Submission Graded",
    "Submission Needs Grading",
    "Upcoming Assignment Alert",
    "Web Conference Invitation",
    "New Discussion Topic",
    "New Discussion Entry",
];

#[derive(FromRow)]
struct Message {
    id: i64,
    created_at: NaiveDateTime,
    user_id: Option<i64>,
    root_account_id: Option<i64>,
    path_type: Option<String>,
    recipient: Option<String>,
    subject: Option<String>,
    body: Option<String>,
    html_body: Option<String>,
    from_name: Option<String>,
    sender: Option<String>,
    reply_to_name: Option<String>,
    context_type: Option<String>,
    url: Option<String>,
    notification_name: Option<String>,
    priority: bool,
}

pub(super) async fn single(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = record(call.field("message").unwrap_or(&R::Nil), "Message")?;
    let created = sqlx::query_scalar("SELECT created_at FROM messages WHERE id=$1")
        .bind(id)
        .fetch_optional(env.pool)
        .await?
        .ok_or_else(|| JobError::not_found("Message"))?;
    deliver(env, id, created).await
}

fn queued(item: &R) -> Result<(i64, NaiveDateTime), JobError> {
    let R::Object { class, .. } = item else {
        return Err(JobError::new("Expected Message::Queued"));
    };
    let R::Int(id) = field(item, "id") else {
        return Err(JobError::new("Invalid queued message id"));
    };
    if class != "Message::Queued" {
        return Err(JobError::new("Expected Message::Queued"));
    }
    let created = instant(
        &api::raised::yaml(&yaml::encode_ruby(field(item, "created_at"))).map_err(job_error)?,
    )?;
    Ok((*id, created))
}

pub(super) async fn batch(env: &Env<'_>, items: &[R]) -> Result<(), JobError> {
    let mut messages = Vec::new();
    if matches!(items.first(), Some(R::ActiveRecord { .. })) {
        for item in items {
            let id = record(item, "Message")?;
            let time = sqlx::query_scalar("SELECT created_at FROM messages WHERE id=$1")
                .bind(id)
                .fetch_optional(env.pool)
                .await?
                .ok_or_else(|| JobError::not_found("Message"))?;
            messages.push((id, time));
        }
    } else if !items.is_empty() {
        let mut keys = items.iter().map(queued).collect::<Result<Vec<_>, _>>()?;
        keys.sort_by_key(|&(_, time)| time);
        let ids = keys.iter().map(|k| k.0).collect::<Vec<_>>();
        let times = keys.iter().map(|k| k.1).collect::<Vec<_>>();
        messages=sqlx::query_as("SELECT id,created_at FROM messages WHERE id=ANY($1)
             AND created_at BETWEEN $2 AND $3 AND (id,created_at) IN (SELECT * FROM unnest($1::bigint[],$4::timestamp[]))
             ORDER BY created_at,id")
            .bind(&ids).bind(times[0]).bind(times.last()).bind(&times).fetch_all(env.pool).await?;
        if messages.len() != keys.len() {
            let missing = ids
                .iter()
                .filter(|id| !messages.iter().any(|(found, _)| found == *id))
                .collect::<Vec<_>>();
            return Err(JobError::new(format!("IDs not found: {missing:?}")));
        }
    }
    for (id, time) in messages {
        if let Err(error) = deliver(env, id, time).await {
            tracing::warn!(id,error=%error.message,"Retrying individual message");
            let run_at: Option<NaiveDateTime> = sqlx::query_scalar(
                "SELECT dispatch_at FROM messages WHERE id=$1 AND created_at=$2",
            )
            .bind(id)
            .bind(time)
            .fetch_one(env.pool)
            .await?;
            let mut conn = env.pool.acquire().await?;
            let now = env.now();
            canvas_db::notify_store::enqueue_dispatch(
                &mut conn,
                &[id],
                run_at.unwrap_or(now),
                now,
                "Etc/UTC",
                now,
            )
            .await?;
        }
    }
    Ok(())
}

enum Outcome {
    Sent,
    Cancelled,
    NoTargets,
    Sending,
}

async fn deliver(env: &Env<'_>, id: i64, time: NaiveDateTime) -> Result<(), JobError> {
    let Some(m)=sqlx::query_as::<_,Message>("UPDATE messages m SET workflow_state='sending',updated_at=$3
      WHERE id=$1 AND created_at=$2 AND workflow_state='staged'
      RETURNING id,created_at,user_id,root_account_id,path_type,\"to\" AS recipient,subject,body,html_body,from_name,
        \"from\" AS sender,reply_to_name,context_type,url,notification_name,
        COALESCE((SELECT n.priority FROM notifications n WHERE n.id=m.notification_id),false) AS priority")
        .bind(id).bind(time).bind(env.now()).fetch_optional(env.pool).await? else{return Ok(())};
    let mut service = false;
    let result = after_write::scope(attempt(env, &m, &mut service)).await;
    let mut reason = None;
    let state = match &result {
        Ok(Outcome::Sending) => return Ok(()),
        Ok(Outcome::Sent) => "sent",
        Ok(Outcome::Cancelled) => "cancelled",
        Ok(Outcome::NoTargets) => {
            reason = Some("No notification targets specified");
            "transmission_error"
        }
        Err(error) if service => {
            reason = Some(error.message.as_str());
            "staged"
        }
        Err(_) if m.path_type.as_deref() == Some("push") => "cancelled",
        Err(_) if m.path_type.as_deref() == Some("email") => "staged",
        Err(_) => return result.map(|_| ()),
    };
    sqlx::query("UPDATE messages SET workflow_state=$3::text,updated_at=$4::timestamp,
       sent_at=CASE WHEN $3='sent' THEN COALESCE(sent_at,$4) ELSE sent_at END,
       dispatch_at=CASE WHEN $3='staged' THEN $4::timestamp + INTERVAL '5 minutes' ELSE dispatch_at END,
       transmission_errors=COALESCE($5,transmission_errors)
       WHERE id=$1 AND created_at=$2 AND workflow_state='sending'")
        .bind(id).bind(time).bind(state).bind(env.now()).bind(reason).execute(env.pool).await?;
    match result {
        Err(error) if !service && error.message.starts_with("450") => Ok(()),
        other => other.map(|_| ()),
    }
}

async fn attempt(env: &Env<'_>, m: &Message, service: &mut bool) -> Result<Outcome, JobError> {
    let kind = m.path_type.as_deref().unwrap_or_default();
    if kind.trim().is_empty() {
        return Ok(Outcome::Sending);
    }
    if kind == "sms" {
        return Ok(Outcome::Cancelled);
    }
    let app = super::super::app();
    let root = match (m.root_account_id.filter(|id| *id != 0), m.user_id) {
        (Some(id), _) => id,
        (None, Some(user)) => {
            match canvas_db::auth_rows::list_pseudonyms_for_user(env.pool, user)
                .await?
                .first()
            {
                Some(p) => p.account_id,
                None => {
                    canvas_web_core::site_admin::default_at(app, env.now())
                        .await
                        .map_err(job_error)?
                        .id
                }
            }
        }
        (None, None) => canvas_web_core::site_admin::id_at(app, env.now())
            .await
            .map_err(job_error)?,
    };
    let call = service_call(env, root).await?;
    let ctx = &call.ctx;
    let raw = canvas_db::notify_store::account_settings(env.pool, root).await?;
    let settings = Settings::parse(raw.as_deref());
    if kind == "slack" {
        if m.context_type.as_deref() == Some("User") {
            return Err(JobError::new("No context root account for Slack"));
        }
        if !settings.truthy("encrypted_slack_key") {
            return Ok(Outcome::Sending);
        }
    }
    if kind == "push" {
        let name = m.notification_name.as_deref().unwrap_or_default();
        let allowed = canvas_db::settings::get(env.pool, "allowed_push_notification_types")
            .await?
            .map_or_else(
                || PUSH_TYPES.contains(&name),
                |list| list.split(',').any(|item| item == name),
            );
        if !allowed || !settings.not_false("enable_push_notifications") {
            return Ok(Outcome::Cancelled);
        }
    }
    *service = mail::feature_enabled(ctx, Some(root), "notification_service")
        .await
        .map_err(job_error)?;
    let to = m.recipient.as_deref().unwrap_or_default();
    let gid = global_id(env.pool, m.id).await.map_err(job_error)?;
    let mut targets = vec![json!(to)];
    let body = match kind {
        "push" => {
            let user = m.user_id.ok_or_else(|| JobError::not_found("User"))?;
            let payload = push_message(
                m.subject.as_deref(),
                m.url.as_deref(),
                global_id(env.pool, user).await.map_err(job_error)?,
            );
            let endpoints = endpoints(env, user).await?;
            if !*service {
                for endpoint in endpoints {
                    publish(env, &endpoint, &payload).await?
                }
                return Ok(Outcome::Sent);
            }
            targets = endpoints.into_iter().map(|e| json!(e.arn)).collect();
            payload
        }
        "slack" if *service => {
            let token = canvas_core::security::decrypt_password(
                settings.str("encrypted_slack_key").unwrap_or_default(),
                settings.str("encrypted_slack_key_salt").unwrap_or_default(),
                "instructure_slack_encrypted_key",
                &ctx.app.encryption_keys,
            )
            .ok_or_else(|| JobError::new("Unable to decrypt Slack key"))?;
            targets = vec![json!({"recipient":to,"access_token":token})];
            m.body.clone().unwrap_or_default()
        }
        "email" => render_mail(ctx, m, gid, to)?,
        _ => return Ok(Outcome::Sending),
    };
    if *service {
        if targets.is_empty() {
            return Ok(Outcome::NoTargets);
        }
        let key = format!("{gid}+{}", m.created_at.and_utc().timestamp());
        for target in targets {
            mail::send_to_target(
                &ctx.app,
                ctx.clock.now(),
                &ctx.request_id(),
                &key,
                &body,
                kind,
                &target,
                m.priority,
            )
            .await
            .map_err(delivery_error)?;
        }
    } else {
        mail::deliver_rendered(to, &body)
            .await
            .map_err(delivery_error)?;
    }
    Ok(Outcome::Sent)
}

fn delivery_error(error: api::Fallback) -> JobError {
    match after_write::raised_exception() {
        Some((_, message)) => JobError::new(message),
        None => job_error(error),
    }
}

fn render_mail(ctx: &Ctx, m: &Message, gid: i64, to: &str) -> Result<String, JobError> {
    for value in [
        Some(to),
        m.subject.as_deref(),
        m.from_name.as_deref(),
        m.reply_to_name.as_deref(),
        m.sender.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if value.contains(['\r', '\n']) {
            return Err(JobError::new("Invalid line break in message header"));
        }
    }
    let id = GlobalId(gid);
    let short = if id.shard() == 0 {
        gid.to_string()
    } else {
        format!("{}~{}", id.shard(), id.local())
    };
    let reply = mail::StoredReply {
        id: m.id,
        short_id: &short,
        epoch: m.created_at.and_utc().timestamp(),
        name: m.reply_to_name.as_deref(),
        error_report_from: if m.context_type.as_deref() == Some("ErrorReport") {
            m.sender.as_deref()
        } else {
            None
        },
    };
    let message = mail::Mail {
        to: to.into(),
        subject: m.subject.clone().unwrap_or_default(),
        text: m.body.clone().unwrap_or_default(),
        html: m.html_body.clone(),
        auto_generated: m.context_type.is_some(),
    };
    Ok(mail::render(
        ctx,
        outgoing_mail::config(),
        &message,
        m.from_name.as_deref(),
        Some(reply),
    ))
}

fn push_message(subject: Option<&str>, url: Option<&str>, user: i64) -> String {
    let android = json!({"data":{"alert":subject,"html_url":url,"user_id":user}}).to_string();
    let ios = json!({"aps":{"alert":subject},"html_url":url,"user_id":user}).to_string();
    json!({"default":subject,"GCM":android,"APNS_SANDBOX":ios,"APNS":ios}).to_string()
}

#[derive(FromRow)]
struct Endpoint {
    id: i64,
    access_token_id: i64,
    token: String,
    arn: String,
    sns_arn: Option<String>,
}

async fn endpoints(env: &Env<'_>, user: i64) -> Result<Vec<Endpoint>, JobError> {
    Ok(sqlx::query_as(
        "SELECT DISTINCT ON(e.token,e.arn) e.id,e.access_token_id,e.token,e.arn,d.sns_arn
          FROM notification_endpoints e JOIN access_tokens a ON a.id=e.access_token_id
          LEFT JOIN developer_keys d ON d.id=a.developer_key_id WHERE a.user_id=$1
          AND a.workflow_state IN ('active','pending') AND e.workflow_state='active'
          ORDER BY e.token,e.arn,e.updated_at DESC",
    )
    .bind(user)
    .fetch_all(env.pool)
    .await?)
}

async fn publish(env: &Env<'_>, endpoint: &Endpoint, payload: &str) -> Result<(), JobError> {
    let credentials = sns::creds(super::super::app().test_mode)
        .map_err(job_error)?
        .ok_or_else(|| JobError::new("Missing SNS credentials"))?;
    let region = endpoint
        .sns_arn
        .as_deref()
        .and_then(sns::arn_region)
        .ok_or_else(|| JobError::new("Missing SNS region"))?;
    let failure = |error: sns::SnsCallError| JobError::new(error.message());
    let client = sns::Client::new(&credentials, region).map_err(failure)?;
    let attrs = match client.get_endpoint_attributes(&endpoint.arn).await {
        Ok(a) => a,
        Err(e) if e.class().ends_with("::NotFound") => Default::default(),
        Err(e) => return Err(failure(e)),
    };
    let owner = global_id(env.pool, endpoint.access_token_id)
        .await
        .map_err(job_error)?
        .to_string();
    let own = attrs.get("CustomUserData") == Some(&owner);
    if !own
        || attrs.get("Enabled").map(String::as_str) != Some("true")
        || attrs.get("Token") != Some(&endpoint.token)
    {
        canvas_db::comm_channels_extra::soft_delete_notification_endpoint(
            env.pool,
            endpoint.id,
            env.now(),
        )
        .await?;
        if own {
            client
                .delete_endpoint(&endpoint.arn)
                .await
                .map_err(failure)?;
        }
    } else {
        client
            .call(&[
                ("Action", "Publish"),
                ("TargetArn", &endpoint.arn),
                ("Message", payload),
                ("MessageStructure", "json"),
                ("Version", "2010-03-31"),
            ])
            .await
            .map_err(failure)?;
    }
    Ok(())
}

#[test]
fn queued_message_keeps_utc_subseconds_and_sns_encodes_platforms_separately() {
    let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 12)
        .unwrap()
        .and_hms_micro_opt(1, 0, 0, 123456)
        .unwrap();
    let value = R::Object {
        class: "Message::Queued".into(),
        ivars: vec![
            (R::Str("id".into()), R::Int(87)),
            (
                R::Str("created_at".into()),
                canvas_jobs::ruby::naive_utc_to_time_with_zone(now),
            ),
        ],
    };
    assert_eq!(queued(&value).unwrap(), (87, now));
    let envelope: serde_json::Value =
        serde_json::from_str(&push_message(Some("Dispatch"), None, 53)).unwrap();
    assert_eq!(envelope["default"], "Dispatch");
    assert_eq!(envelope["APNS"], envelope["APNS_SANDBOX"]);
    let parse = |key: &str| {
        serde_json::from_str::<serde_json::Value>(envelope[key].as_str().unwrap()).unwrap()
    };
    assert_eq!(
        parse("GCM"),
        json!({"data":{"alert":"Dispatch","html_url":null,"user_id":53}})
    );
    assert_eq!(
        parse("APNS"),
        json!({"aps":{"alert":"Dispatch"},"html_url":null,"user_id":53})
    );
}
