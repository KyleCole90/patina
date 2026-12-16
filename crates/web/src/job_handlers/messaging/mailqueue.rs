use super::{Call, Env, JobError, PerformableMethod, R, RubyJob, RubyOptions, ruby};
use canvas_jobs::ruby::Sender;
use canvas_web_core::routes::{auth::otp_mail::config_file, misc::yaml_to_json_simple};
use serde_json::Value;

const PROCESSOR: &str = "IncomingMailProcessor::IncomingMessageProcessor";

pub(super) async fn queue(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(raw) = config_file("incoming_mail") else {
        return Ok(());
    };
    let config = yaml_to_json_simple(&raw);
    let mut conn = env.pool.acquire().await?;
    for (job, singleton) in workers(&config, env.local) {
        let options = RubyOptions {
            singleton: Some(singleton),
            shard_id: call.shard_id,
            ..Default::default()
        };
        ruby::enqueue(&mut conn, &job, &options, env.now())
            .await
            .map_err(|e| JobError::new(format!("queue mailbox: {e:?}")))?;
    }
    Ok(())
}

fn mailboxes(config: &Value) -> Vec<Option<R>> {
    if config["dedicated_workers_per_mailbox"] != true {
        return vec![None];
    }
    let mut targets = Vec::new();
    for (protocol, defaults) in config.as_object().into_iter().flatten() {
        if !matches!(protocol.as_str(), "imap" | "directory" | "pop3" | "sqs") {
            continue;
        }
        let accounts = defaults["accounts"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(defaults));
        for account in accounts {
            let get = |k: &str| account.get(k).unwrap_or(&defaults[k]).as_str();
            targets.push(Some(
                get("address")
                    .or_else(|| get("username"))
                    .map_or(R::Nil, |s| R::Str(s.into())),
            ));
        }
    }
    targets
}

fn workers(config: &Value, local: bool) -> Vec<(RubyJob, String)> {
    let enabled = config["run_periodically"]
        .as_bool()
        .unwrap_or_else(|| config["poll_interval"] == 0 && config["ignore_stdin"] == true);
    if !enabled {
        return vec![];
    }
    let targets = mailboxes(config);
    let mut jobs = Vec::new();
    let object = |class: &str| R::Object {
        class: class.into(),
        ivars: vec![],
    };
    for worker in 0..config["workers"].as_i64().unwrap_or(1) {
        for target in &targets {
            let mut singleton = format!("{PROCESSOR}#process:{worker}");
            let mut options = vec![(R::Symbol("worker_id".into()), R::Int(worker))];
            if let Some(address) = target {
                singleton.push(':');
                if let R::Str(s) = address {
                    singleton.push_str(s)
                }
                options.push((R::Symbol("mailbox_account_address".into()), address.clone()));
            }
            let method = PerformableMethod::on_object(
                PROCESSOR,
                vec![
                    (
                        R::Str("message_handler".into()),
                        object("IncomingMail::MessageHandler"),
                    ),
                    (
                        R::Str("error_reporter".into()),
                        object("ErrorReport::Reporter"),
                    ),
                ],
                "process",
            )
            .arg(R::Hash(options))
            .sender(if local { Sender::Other } else { Sender::Bypass });
            jobs.push((RubyJob::PerformableMethod(method), singleton));
        }
    }
    jobs
}

#[test]
fn mailbox_workers_have_distinct_singletons_and_inherit_addresses() {
    use serde_json::json;
    assert!(
        workers(
            &json!({"run_periodically":false,"poll_interval":0,"ignore_stdin":true}),
            true
        )
        .is_empty()
    );
    let jobs = workers(
        &json!({"run_periodically":true,"workers":2,"dedicated_workers_per_mailbox":true,
        "imap":{"username":"one@example.invalid","accounts":[{},{"address":"two@example.invalid"}]}}),
        true,
    );
    assert_eq!(jobs.len(), 4);
    assert!(jobs[0].1.ends_with(":0:one@example.invalid"));
    assert!(jobs[3].1.ends_with(":1:two@example.invalid"));
    let jobs = workers(&json!({"poll_interval":0,"ignore_stdin":true}), true);
    assert_eq!(jobs[0].1, format!("{PROCESSOR}#process:0"));
    assert!(!jobs[0].0.handler().contains("mailbox_account_address"));
}
