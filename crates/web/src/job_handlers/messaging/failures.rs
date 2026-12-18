//! SQS delivery failures and SES bounces. Acknowledge a queue message
//! only after its database work and any endpoint cleanup have completed.
use super::{
    Call, Env, JobError, PerformableMethod, R, RubyJob, RubyOptions, job_error, ruby, service_call,
    yaml,
};
use canvas_db::{auth_rows, comm_channels_extra as endpoints};
use canvas_jobs::{queue::priority, ruby::Sender};
use canvas_web_core::{
    api::paginate::ruby_to_i,
    aws_sigv4::Creds,
    routes::{
        auth::{
            cc_extra,
            otp_mail::{config_file, sqs_call},
            sns,
        },
        misc::yaml_to_json_simple,
        speedgrader::common::json_to_ruby_yaml,
    },
};
use chrono::{DateTime, NaiveDateTime, TimeDelta};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

struct Queue {
    creds: Creds,
    region: String,
    endpoint: String,
}

impl Queue {
    fn new(config: &Value, local: bool, failures: bool) -> Result<Self, JobError> {
        let get = |k: &str| config[k].as_str().filter(|v| !v.is_empty());
        let region = get("region").unwrap_or("us-east-1").to_owned();
        let endpoint = get("endpoint")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("https://sqs.{region}.amazonaws.com"));
        let creds = if failures {
            // NotificationFailureProcessor always passes a
            // Canvas::AwsCredentialProvider, so the yml keys are never used.
            let vault = config["vault_credential_path"].as_str();
            canvas_web_core::vault::aws_provider_credentials("notification_failures_creds", vault, local)
                .map_err(|(_, message)| JobError::new(message))?
        } else {
            // BounceNotificationProcessor: config.slice(:access_key_id,
            // :secret_access_key, :region, :endpoint), else the SDK's chain.
            match (get("access_key_id"), get("secret_access_key")) {
                (Some(k), Some(s)) => Creds {
                    access_key_id: k.into(),
                    secret_access_key: s.into(),
                    session_token: None,
                },
                _ => Creds::from_env().ok_or_else(|| JobError::new("unable to sign request without credentials set"))?,
            }
        };
        Ok(Self {
            creds,
            region,
            endpoint,
        })
    }

    async fn request(&self, env: &Env<'_>, op: &str, body: Value) -> Result<Value, JobError> {
        sqs_call(
            &self.creds,
            &self.region,
            &self.endpoint,
            op,
            &body,
            env.now().and_utc(),
        )
        .await
        .map_err(job_error)
    }
}

pub(super) async fn poll(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let tag = call.tag.strip_prefix("periodic: ").unwrap_or(&call.tag);
    let failures = tag == "NotificationFailureProcessor.process";
    let (file, key, default) = if failures {
        (
            "notification_failures",
            "notification_failure_queue_name",
            "notification-service-failures",
        )
    } else {
        (
            "bounce_notifications",
            "bounce_queue_name",
            "canvas_notifications_bounces",
        )
    };
    let Some(raw) = config_file(file) else {
        // The class fans out before the instance checks enabled?.
        if tag == "BounceNotificationProcessor.process" {
            spawn_processors(env, call, &Value::Null).await?;
        }
        return Ok(());
    };
    let config = yaml_to_json_simple(&raw);
    if tag == "BounceNotificationProcessor.process" {
        spawn_processors(env, call, &config).await?;
    }
    let queue = Queue::new(&config, env.local, failures)?;
    let name = config[key].as_str().unwrap_or(default);
    let response = queue
        .request(env, "GetQueueUrl", json!({"QueueName":name}))
        .await?;
    let url = response["QueueUrl"]
        .as_str()
        .ok_or_else(|| JobError::new("missing QueueUrl"))?;
    let wait = config["wait_time_seconds"].as_u64().unwrap_or(20);
    let idle = Duration::from_secs(config["idle_timeout"].as_u64().unwrap_or(10));
    let high = Duration::from_secs(if failures {
        config["iteration_high_water"].as_u64().unwrap_or(300)
    } else {
        300
    });
    let start = Instant::now();
    let mut last = start;
    // Aws::SQS::QueuePoller asks for every attribute.
    let mut request = json!({"QueueUrl":url,"WaitTimeSeconds":wait,"MaxNumberOfMessages":1,
        "AttributeNames":["All"],"MessageAttributeNames":["All"]});
    if let Some(v) = config["visibility_timeout"].as_u64() {
        request["VisibilityTimeout"] = json!(v);
    }
    while start.elapsed() < high {
        let response = queue
            .request(env, "ReceiveMessage", request.clone())
            .await?;
        let Some(msg) = response["Messages"].as_array().and_then(|a| a.first()) else {
            if last.elapsed() >= idle {
                break;
            }
            continue;
        };
        let body = msg["Body"]
            .as_str()
            .ok_or_else(|| JobError::new("missing SQS body"))?;
        if failures {
            // The failure poller discards malformed JSON. The bounce poller
            // instead raises and leaves the message visible for a retry.
            if let Ok(summary) = serde_json::from_str::<Value>(body) {
                failure(env, &summary).await?;
            }
        } else {
            let outer: Value =
                serde_json::from_str(body).map_err(|e| JobError::new(e.to_string()))?;
            let inner: Value = serde_json::from_str(outer["Message"].as_str().unwrap_or_default())
                .map_err(|e| JobError::new(e.to_string()))?;
            if !inner["bounce"].is_null() {
                bounce(env, &inner["bounce"]).await?;
            }
        }
        // Aws::SQS::QueuePoller deletes through the batch API even for one message.
        let entry = json!({"Id":msg["MessageId"],"ReceiptHandle":msg["ReceiptHandle"]});
        queue
            .request(
                env,
                "DeleteMessageBatch",
                json!({"QueueUrl":url,"Entries":[entry]}),
            )
            .await?;
        last = Instant::now();
    }
    Ok(())
}

async fn spawn_processors(env: &Env<'_>, call: &Call, config: &Value) -> Result<(), JobError> {
    let key = format!(
        "bounce_processors_for_region_{}",
        config["region"].as_str().unwrap_or_default()
    );
    let count = canvas_db::settings::get(env.pool, &key).await?;
    let count = ruby_to_i(count.as_deref().unwrap_or("0"));
    if count <= 0 {
        return Ok(());
    }
    let mut defaults =
        json!({"bounce_queue_name":"canvas_notifications_bounces","idle_timeout":10});
    if let (Some(map), Some(extra)) = (defaults.as_object_mut(), config.as_object()) {
        map.extend(extra.clone());
    }
    let fields = defaults
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (R::Symbol(k.clone()), json_to_ruby_yaml(v)))
        .collect();
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_object(
            "BounceNotificationProcessor",
            vec![(R::Str("config".into()), R::Hash(fields))],
            "process",
        )
        .sender(if env.local {
            Sender::Other
        } else {
            Sender::Bypass
        }),
    );
    let opts = RubyOptions {
        shard_id: call.shard_id,
        priority: priority::LOW,
        ..Default::default()
    };
    let mut conn = env.pool.acquire().await?;
    for _ in 0..count {
        ruby::enqueue(&mut conn, &job, &opts, env.now())
            .await
            .map_err(|e| JobError::new(format!("queue bounce processor: {e:?}")))?;
    }
    Ok(())
}

async fn failure(env: &Env<'_>, summary: &Value) -> Result<(), JobError> {
    let global = &summary["global_id"];
    let key = global
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| global.to_string());
    let mut parts = key.split('+');
    let Some(mut id) = parts.next().and_then(|s| s.parse::<i64>().ok()) else {
        return Ok(());
    };
    // Message.where(id: global_id) routes to the message's home shard.
    let remote;
    let pool = if id >= 10_000_000_000_000 {
        let shard = id / 10_000_000_000_000;
        id %= 10_000_000_000_000;
        if shard == env.current_shard_id().await? {
            env.pool
        } else {
            let Some(p) = canvas_db::shards::shard_pool(env.pool, shard).await? else {
                return Ok(());
            };
            remote = p;
            &remote
        }
    } else {
        env.pool
    };
    let timestamp = parts
        .next()
        .map(|s| {
            DateTime::from_timestamp(ruby_to_i(s), 0)
                .map(|d| d.naive_utc())
                .ok_or_else(|| JobError::new("invalid notification timestamp"))
        })
        .transpose()?;
    let row:Option<(NaiveDateTime,Option<i64>)>=sqlx::query_as("SELECT created_at,user_id FROM messages WHERE id=$1 AND ($2::timestamp IS NULL OR (created_at>=$2 AND created_at<$2 + interval '1 second')) LIMIT 1")
        .bind(id).bind(timestamp).fetch_optional(pool).await?;
    let Some((created, user)) = row else {
        return Ok(());
    };
    let error = summary["error"].as_str();
    sqlx::query("UPDATE messages SET workflow_state=CASE WHEN workflow_state IN ('created','staged','sending','sent','dashboard','closed') THEN 'transmission_error' ELSE workflow_state END,
        transmission_errors=COALESCE($3,transmission_errors),updated_at=$4 WHERE id=$1 AND created_at=$2")
        .bind(id).bind(created).bind(error).bind(env.now()).execute(pool).await?;
    if error.is_some_and(|s| s.contains("EndpointDisabled")) {
        let rows:Vec<endpoints::UserNotificationEndpointRow>=sqlx::query_as("SELECT ep.id,ep.access_token_id,ep.arn,dk.sns_arn FROM notification_endpoints ep
            JOIN access_tokens t ON t.id=ep.access_token_id LEFT JOIN developer_keys dk ON dk.id=t.developer_key_id
            WHERE t.user_id=$1 AND t.workflow_state IN ('active','pending') AND ep.workflow_state='active' AND ep.arn=$2")
            .bind(user).bind(summary["error_context"].as_str()).fetch_all(pool).await?;
        if !rows.is_empty() {
            let creds = sns::creds(env.local).map_err(job_error)?;
            for row in rows {
                endpoints::soft_delete_notification_endpoint(pool, row.id, env.now()).await?;
                cc_extra::delete_platform_endpoint(pool, &row, creds.as_ref())
                    .await
                    .map_err(job_error)?;
            }
        }
    }
    Ok(())
}

async fn bounce(env: &Env<'_>, bounce: &Value) -> Result<(), JobError> {
    let recipients = bounce["bouncedRecipients"]
        .as_array()
        .ok_or_else(|| JobError::new("missing bounced recipients"))?;
    let timestamp = bounce["timestamp"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.naive_utc());
    let permanent = bounce["bounceType"] == "Permanent";
    let suppressed = bounce["bounceSubType"] == "Suppressed";
    let details = yaml::encode_ruby(&json_to_ruby_yaml(bounce));
    let (field, updates) = if suppressed {
        (
            "last_suppression_bounce_at",
            "last_suppression_bounce_at=$3, updated_at=$4",
        )
    } else if permanent {
        (
            "last_bounce_at",
            "last_bounce_at=$3, updated_at=NOW(), bounce_count=bounce_count+1,last_bounce_details=$4",
        )
    } else {
        (
            "last_transient_bounce_at",
            "last_transient_bounce_at=$3,updated_at=$4,last_transient_bounce_details=$5",
        )
    };
    for recipient in recipients {
        let query=format!("UPDATE communication_channels SET {updates} WHERE lower(path)=lower($1) AND workflow_state<>'retired'
            AND path_type IN ('email','personal_email') AND bounce_count<1 AND ({field} IS NULL OR updated_at<$2) RETURNING id,user_id");
        let mut query = sqlx::query_as::<_, (i64, i64)>(&query)
            .bind(recipient["emailAddress"].as_str())
            .bind(env.now() - TimeDelta::hours(1))
            .bind(timestamp);
        if suppressed || !permanent {
            query = query.bind(env.now());
        }
        if !suppressed {
            query = query.bind(&details);
        }
        let changed = query.fetch_all(env.pool).await?;
        if permanent && !changed.is_empty() {
            let root = canvas_web_core::site_admin::default_at(super::super::app(), env.now())
                .await
                .map_err(job_error)?;
            let service = service_call(env, root.id).await?;
            for (id, user) in changed {
                if let Some(cc) =
                    auth_rows::find_comm_channel_by_id_for_user(env.pool, user, id, true).await?
                {
                    canvas_web_auth::routes::auth::update_bouncing_message(&service, &cc)
                        .await
                        .map_err(job_error)?;
                }
            }
        }
    }
    Ok(())
}
