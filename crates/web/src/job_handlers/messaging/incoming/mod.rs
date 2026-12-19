//! `IncomingMailProcessor::IncomingMessageProcessor#process` and
//! `IncomingMailProcessor::Instrumentation.process` (and its periodic job).

mod mailbox;
mod mime;
mod reply;

use canvas_core::yaml::{self, Value as Y};
use canvas_jobs::worker::{Env, JobError};

use super::{Call, R, field, text};

pub(super) async fn process(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(cfg) = mailbox::load_config() else {
        return Ok(());
    };
    let opts = call.args.first().unwrap_or(&R::Nil);
    let target_address = text(field(opts, "mailbox_account_address"));
    let worker_id = match field(opts, "worker_id") {
        R::Int(i) if *i >= 0 => Some(*i as u64),
        R::UInt(i) => Some(*i),
        _ => None,
    };
    let stride = worker_id.and_then(|offset| {
        (cfg.workers > 1).then_some(mailbox::Stride {
            offset,
            stride: cfg.workers as u64,
        })
    });

    for account in &cfg.accounts {
        if let Some(addr) = target_address {
            if account.address != addr {
                continue;
            }
        }
        if let Err(e) = process_account(env, account, stride).await {
            tracing::error!(
                address = %account.address,
                error = %e.message,
                "incoming_message_processor account error"
            );
        }
    }
    Ok(())
}

async fn process_account(
    env: &Env<'_>,
    account: &mailbox::MailboxAccount,
    stride: Option<mailbox::Stride>,
) -> Result<(), JobError> {
    let mut box_conn = mailbox::Mailbox::connect(account).await?;
    let mut pending = box_conn.begin(stride).await?;
    while let Some(msg) = box_conn.next(&mut pending).await? {
        let msg = &msg;
        match mime::parse_mail(&msg.raw) {
            Ok(parsed) if parsed.errors.is_empty() => {
                if let Some(tag) = mime::extract_address_tag(&parsed, &account.address) {
                    if !mime::is_bounce(&parsed) {
                        let (body, html_body) = mime::extract_body(&parsed);
                        if let Err(e) =
                            reply::handle(env, &account.address, &body, html_body, &parsed, &tag)
                                .await
                        {
                            // process_message: CanvasErrors.capture_exception(
                            //   error_report_category, e, from:, to: message.to.to_s)
                            let data = Y::Hash(vec![
                                (
                                    Y::Symbol("from".into()),
                                    parsed.from.first().map_or(Y::Nil, |f| Y::Str(f.clone())),
                                ),
                                (Y::Symbol("to".into()), Y::Str(format!("{:?}", parsed.to))),
                            ]);
                            let _ = reply::log_error_report(
                                env.pool,
                                "incoming_message_processor",
                                &e.message,
                                "",
                                None,
                                &yaml::encode(&data),
                                env.now(),
                            )
                            .await;
                        } else {
                            let escaped = account.escaped_address();
                            crate::job_handlers::statsd::distributed_increment(
                                &format!("incoming_mail_processor.incoming_message_processed.{escaped}"),
                                Some("incoming_mail_processor.incoming_message_processed"),
                                &[("mailbox", &escaped)],
                            )
                            .await;
                            if let Some(date) = parsed.date {
                                let age_ms = (env.now().and_utc() - date).num_seconds() * 1000;
                                crate::job_handlers::statsd::timing(
                                    &format!("incoming_mail_processor.message_age.{escaped}"),
                                    age_ms,
                                    Some("incoming_mail_processor.message_age"),
                                    &[("mailbox", &escaped)],
                                )
                                .await;
                            }
                        }
                    }
                }
                box_conn.delete_message(msg).await?;
            }
            Ok(parsed) => {
                box_conn.move_message(msg, &account.error_folder).await?;
                let _ = reply::log_error_report(
                    env.pool,
                    "incoming_message_processor",
                    "Error parsing email",
                    &parsed.errors.join("\n"),
                    parsed.from.first().map(String::as_str),
                    // `to: message.to.to_s`, the Array's inspect string
                    &canvas_core::yaml::encode(&canvas_core::yaml::Value::Hash(vec![(
                        canvas_core::yaml::Value::Symbol("to".into()),
                        canvas_core::yaml::Value::Str(format!("{:?}", parsed.to)),
                    )])),
                    env.now(),
                )
                .await;
            }
            Err(err) => {
                box_conn.move_message(msg, &account.error_folder).await?;
                let _ = reply::log_error_report(
                    env.pool,
                    "incoming_message_processor",
                    "Error parsing email",
                    &err,
                    None,
                    "--- {}\n",
                    env.now(),
                )
                .await;
            }
        }
    }
    box_conn.finish().await;
    Ok(())
}

pub(in crate::job_handlers) async fn instrumentation(_env: &Env<'_>) -> Result<(), JobError> {
    let Some(cfg) = mailbox::load_config() else {
        return Ok(());
    };
    // Rails collects every count before publishing. If two accounts have
    // the same escaped identifier, the final value wins, including nil.
    let mut gauges = indexmap::IndexMap::new();
    for account in &cfg.accounts {
        let count = mailbox::unprocessed_message_count(account).await?;
        gauges.insert(account.escaped_address(), count);
    }
    for (escaped, count) in gauges {
        if let Some(count) = count {
            crate::job_handlers::statsd::gauge(
                &format!("incoming_mail_processor.mailbox_queue_size.{escaped}"),
                count,
                Some("incoming_mail_processor.mailbox_queue_size"),
                &[("identifier", &escaped)],
            )
            .await;
        }
    }
    Ok(())
}

pub(in crate::job_handlers) async fn gauge(name: &str, count: i64) {
    crate::job_handlers::statsd::gauge(name, count, None, &[]).await;
}
