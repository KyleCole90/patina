//! Attachment.submit_to_canvadocs walks ids in primary-key order. The
//! per-record callback retries a failed upload without holding up the batch.
use super::{Call, Clock, Env, JobError, R};
use canvas_db::{canvadoc_rows as docs, files_store};
use canvas_jobs::{
    queue,
    ruby::{self, PerformableMethod, RubyJob, Sender},
};
use canvas_web_core::{
    api,
    ctx::Ctx,
    routes::{
        files::{self, canvadoc_session as session},
        lti::crypto,
    },
};
use serde_json::{Value, json};
fn error(e: api::Fallback) -> JobError {
    JobError::new(e.0)
}
pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let pool = env.pool;
    let (ids, attempt) = match (&call.receiver, call.args.as_slice()) {
        (R::ActiveRecord { id, .. }, []) => (vec![*id], 1),
        (R::ActiveRecord { id, .. }, [R::Int(attempt)]) => (vec![*id], *attempt),
        (_, [R::Array(ids)]) => {
            let mut ids: Vec<i64> = ids
                .iter()
                .filter_map(|id| match id {
                    R::Int(v) => Some(*v),
                    R::Str(s) => s.parse().ok(),
                    _ => None,
                })
                .collect();
            ids.sort_unstable();
            ids.dedup();
            (ids, 1)
        }
        _ => return Err(JobError::new("Invalid document conversion arguments")),
    };
    for id in ids {
        let Some(att) = files_store::attachment_by_id(pool, id).await? else {
            if matches!(call.receiver, R::ActiveRecord { .. }) {
                return Err(JobError::not_found("Attachment"));
            }
            continue;
        };
        if docs::canvadocs_settings(pool).await?.is_none() {
            continue;
        }
        let root = att
            .root_account_id
            .ok_or_else(|| JobError::not_found("Account"))?;
        let root = canvas_db::accounts::find(pool, root)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
        let ctx = Ctx::for_service(
            super::super::app(),
            Clock::Frozen(env.now().and_utc()),
            root,
        );
        let service = api::Call {
            ctx,
            params: Default::default(),
            enc: Default::default(),
            origin: String::new(),
        };
        let Some(config) = session::enabled(&service, id).await.map_err(error)? else {
            continue;
        };
        let now = env.now();
        let doc = match docs::document(pool, id).await? {
            Some(d) => d,
            None => docs::create_document(pool, id, now).await?,
        };
        if doc.document_id.as_deref().is_none_or(str::is_empty) {
            let url = files::attachment_public_url(&service, &att)
                .await
                .map_err(error)?;
            let plugins = match call.keyword("preferred_plugins") {
                Some(R::Array(items)) => Value::Array(
                    items
                        .iter()
                        .filter_map(|v| match v {
                            R::Str(s) | R::Symbol(s) => Some(json!(s)),
                            _ => None,
                        })
                        .collect(),
                ),
                _ => Value::Null,
            };
            let mut data = json!({"url":url,"preferred_plugins":plugins});
            let annotation = config
                .get("annotations_supported")
                .is_some_and(|v| v.as_bool() == Some(true) || v.as_str() == Some("true"));
            if annotation {
                data["annotatable"] = match call.keyword("wants_annotation") {
                    Some(R::Bool(v)) => json!(v),
                    _ => Value::Null,
                };
            }
            let submitted:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.attachment_associations WHERE attachment_id=$1 AND context_type='Submission')").bind(id).fetch_one(pool).await?;
            if submitted {
                let key = canvas_web_core::security_yml::jwt_encryption_key().map_err(error)?;
                let token = crypto::sign_jwt_hs256(
                    &json!({"id":id,"exp":now.and_utc().timestamp()+3600}),
                    key,
                );
                data["canvas_metadata"] = json!({"base_url":canvas_web_core::notifications::base_url(&service.ctx),"attachment_jwt":token});
            }
            let response = session::client_for(&config)
                .post(&service, "documents", data.clone())
                .await
                .unwrap_or(Value::Null);
            let failure = if let Some(remote) = response["id"].as_str() {
                match sqlx::query("UPDATE public.canvadocs SET document_id=$2, process_state=$3, has_annotations=$4, updated_at=$5 WHERE id=$1").bind(doc.id).bind(remote).bind(response["status"].as_str()).bind(data["annotatable"].as_bool()).bind(now).execute(pool).await{
 Ok(_)=>None,
 Err(sqlx::Error::Database(e)) if e.is_unique_violation()=>{
 let msg=format!("ERROR:  {}\nDETAIL:  Key (document_id)=({remote}) already exists.\n",e.message());
 Some(("ActiveRecord::RecordNotUnique",format!("PG::UniqueViolation: {msg} caused by {msg}")))
 }
 Err(e)=>return Err(e.into())
 }
            } else if response.is_null() {
                Some((
                    "Canvadoc::UploadTimeout",
                    "no response received (request timed out?)".to_string(),
                ))
            } else {
                Some(("RuntimeError", response.to_string()))
            };
            if let Some((category, message)) = failure {
                docs::upload_failed(pool, id, now).await?;
                super::capture::doc_error(
                    env,
                    call.job_id,
                    id,
                    data["annotatable"].as_bool(),
                    category,
                    &message,
                )
                .await?;
                if let (Some(kind), Some(cid)) = (att.context_type.as_deref(), att.context_id) {
                    files_store::touch_context(pool, kind, cid, now).await?;
                }
                if attempt <= 5 {
                    let mut method =
                        PerformableMethod::on_record("Attachment", id, "submit_to_canvadocs")
                            .sender(Sender::SelfObject)
                            .arg(R::Int(attempt + 1));
                    if let Some(R::Hash(fields)) = call.field("kwargs") {
                        for (k, v) in fields {
                            if let R::Symbol(key) | R::Str(key) = k {
                                method = method.kwarg(key, v.clone())
                            }
                        }
                    }
                    let opts = ruby::RubyOptions {
                        priority: queue::priority::LOW,
                        strand: queue::Strand::N("canvadocs_retries".into(), None),
                        shard_id: call.shard_id,
                        run_at: Some(now + chrono::TimeDelta::minutes(5 * attempt)),
                        ..Default::default()
                    };
                    let mut conn = pool.acquire().await?;
                    ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(method), &opts, now)
                        .await
                        .map_err(|e| JobError::new(format!("{e:?}")))?;
                }
                continue;
            }
        }
        docs::processing(pool, id, now).await?;
        if let (Some(kind), Some(cid)) = (att.context_type.as_deref(), att.context_id) {
            files_store::touch_context(pool, kind, cid, now).await?;
        }
    }
    Ok(())
}
