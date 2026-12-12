//! Lti::AssetProcessorNotifier and the discussion contribution notifier.
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::{Engine, engine::general_purpose::STANDARD};
use canvas_db::{files_store, lti_ags::{self as rows, ApAssignmentCtx, ApSubmissionRow, AssetLocator}};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::super::{Env, crypto, notice_handlers, service_gates};
use crate::api::{Fallback, raised};
use crate::file_store::{LocalStore, resolve_storage_location};

async fn historical(env: &Env<'_>, mut sub: ApSubmissionRow, attempt: i32) -> Result<Option<ApSubmissionRow>, Fallback> {
    for raw in rows::submission_version_yamls(env.pool, sub.id).await? {
        let value = raised::yaml_json_utc(&raised::yaml(&raw)?)?;
        if value["attempt"].as_i64() == Some(attempt.into()) {
            sub.attempt = Some(attempt);
            sub.submission_type = value["submission_type"].as_str().map(str::to_owned);
            sub.body = value["body"].as_str().map(str::to_owned);
            sub.group_id = value["group_id"].as_i64();
            sub.real_submitter_id = value["real_submitter_id"].as_i64();
            sub.attachment_ids = value["attachment_ids"].as_str().map(str::to_owned);
            sub.attachment_id = value["attachment_id"].as_i64();
            return Ok(Some(sub));
        }
    }
    Ok(None)
}

fn attachments(sub: &ApSubmissionRow, shard: i64) -> Vec<i64> {
    service_gates::attachment_ids(&json!({"attachment_ids":sub.attachment_ids, "attachment_id":sub.attachment_id}), shard)
}

async fn original(env: &Env<'_>, assignment: i64, sub: ApSubmissionRow) -> Result<Option<ApSubmissionRow>, Fallback> {
    let Some(group) = sub.group_id else { return Ok(Some(sub)) };
    if sub.real_submitter_id == Some(sub.user_id) {
        return Ok(Some(sub));
    }
    let attempt = sub.attempt.unwrap_or_default();
    let source = async |uid| -> Result<Option<ApSubmissionRow>, Fallback> {
        let Some(found) = rows::find_ap_active_submission(env.pool, assignment, uid).await?
            .filter(|s| s.group_id == Some(group)) else { return Ok(None) };
        if attempt > 0 && found.attempt != Some(attempt) {
            return historical(env, found, attempt).await;
        }
        Ok(Some(found))
    };
    if let Some(uid) = sub.real_submitter_id && let Some(found) = source(uid).await? {
        return Ok(Some(found));
    }
    let text = sub.submission_type.as_deref() == Some("online_text_entry");
    let file = if text { None } else { attachments(&sub, env.shard).first().copied() };
    if let Some(uid) = rows::group_asset_owner(env.pool, assignment, group, sub.attempt.filter(|_| text), file).await? {
        return source(uid).await;
    }
    Ok(None)
}

async fn active_processors(env: &Env<'_>, assignment: i64, processor: Option<i64>, notice: &str) -> Result<bool, Fallback> {
    let ids: Vec<_> = rows::list_support_processors(env.pool, assignment).await?.into_iter()
        .filter(|ap| ap.workflow_state == "active" && processor.is_none_or(|id| id == ap.id))
        .map(|ap| ap.context_external_tool_id).collect();
    if rows::list_support_notice_handlers(env.pool, &ids).await?.iter().any(|h| h.workflow_state == "active" && h.notice_type == notice) {
        notice_handlers::ensure_delivery_available(env.pool, env.call.ctx.app.test_mode).await?;
    }
    Ok(!ids.is_empty())
}

struct Asset(AssetLocator, String);

async fn file_asset(env: &Env<'_>, submission: i64, att: &files_store::AttachmentRow) -> Result<Option<Asset>, Fallback> {
    let locator = AssetLocator::File(att.id);
    if rows::asset_has_checksum(env.pool, submission, locator).await? { return Ok(None); }
    let store = LocalStore::from_env(env.call.ctx.app.test_mode)?;
    let (id, name) = resolve_storage_location(env.pool, att).await?.ok_or_else(|| Fallback::nil_method("split"))?;
    let bytes = store.read(id, &name).map_err(|_| Fallback::raised("Errno::ENOENT",
        format!("No such file or directory @ rb_sysopen - {}", store.rails_full_filename(id, &name))))?;
    Ok(Some(Asset(locator, STANDARD.encode(Sha256::digest(bytes)))))
}

async fn save(env: &Env<'_>, assignment: &ApAssignmentCtx, submission: i64, assets: Vec<Asset>) -> Result<Response, Fallback> {
    for Asset(locator, digest) in assets {
        rows::save_notice_asset(env.pool, submission, assignment.root_account_id, locator, &digest,
            &crypto::random_uuid_v4(), env.call.ctx.clock.now().naive_utc()).await.map_err(Fallback::after_write)?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub(super) async fn submission(
    env: &Env<'_>, asg: &ApAssignmentCtx, processor: i64, sub: ApSubmissionRow, attempt: i32,
) -> Result<Response, Fallback> {
    let version = if attempt > 0 {
        historical(env, sub.clone(), attempt).await?.unwrap_or(sub)
    } else { sub };
    let Some(sub) = original(env, asg.id, version).await? else {
        return Ok(env.call.enc.render(StatusCode::NOT_FOUND, json!({"errors":{
            "error_code":"groupmate_submission_not_found", "message":"Groupmate submission could not be found"
        }})));
    };
    let kind = sub.submission_type.as_deref();
    if asg.submission_types.as_deref() == Some("discussion_topic")
        || !matches!(kind, Some("online_upload" | "online_text_entry"))
        || !active_processors(env, asg.id, Some(processor), "LtiAssetProcessorSubmissionNotice").await?
    {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let mut assets = Vec::new();
    if kind == Some("online_text_entry") {
        let locator = AssetLocator::Text(sub.attempt.unwrap_or_default());
        if !rows::asset_has_checksum(env.pool, sub.id, locator).await? {
            let body = sub.body.ok_or_else(|| Fallback::raised("TypeError", "no implicit conversion of nil into String".into()))?;
            assets.push(Asset(locator, STANDARD.encode(Sha256::digest(body.as_bytes()))));
        }
    } else {
        for att in files_store::attachments_by_ids(env.pool, &attachments(&sub, env.shard)).await? {
            let visible = match (att.context_type.as_deref(), att.context_id) {
                (Some("User"), id) => id == Some(sub.user_id) || att.user_id == Some(sub.user_id),
                (Some("Group"), Some(id)) => Some(id) == sub.group_id || canvas_db::lti_rows::is_group_member(env.pool, id, sub.user_id).await?,
                (Some("Assignment"), Some(id)) => id == asg.id && att.workflow_state.as_deref() == Some("available"),
                _ => false,
            };
            if visible && let Some(asset) = file_asset(env, sub.id, &att).await? { assets.push(asset); }
        }
    }
    save(env, asg, sub.id, assets).await
}

pub(super) async fn discussion(
    env: &Env<'_>, asg: &ApAssignmentCtx, topic: i64, sub: &ApSubmissionRow,
) -> Result<Response, Fallback> {
    let entries = rows::discussion_notice_versions(env.pool, topic, sub.user_id).await?;
    if entries.is_empty() { return Ok(StatusCode::NO_CONTENT.into_response()); }
    if crate::dynamic_settings::rails_env(env.call.ctx.app.test_mode) == "production" {
        use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R};
        let opts = RubyOptions { shard_id: ruby::shard_id_from_default(env.shard), ..RubyOptions::default() };
        let mut conn = env.pool.acquire().await?;
        for batch in entries.chunks(100) {
            let record = |class: &str, id| R::ActiveRecord { class: class.into(), id };
            let versions = batch.iter().map(|(id, _, _)| record("DiscussionEntryVersion", *id)).collect();
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_class("Lti::AssetProcessorDiscussionNotifier", "notify_asset_processors_of_discussion")
                    .kwarg("assignment", record("Assignment", asg.id))
                    .kwarg("submission", record("Submission", sub.id))
                    .kwarg("discussion_entry_versions", R::Array(versions))
                    .kwarg("contribution_status", R::Str("Submitted".into()))
                    .kwarg("current_user", record("User", sub.user_id))
                    .kwarg("asset_processor", R::Nil)
                    .kwarg("tool_id", R::Nil),
            );
            ruby::enqueue(&mut conn, &job, &opts, env.call.ctx.clock.now().naive_utc()).await.map_err(Fallback::after_write)?;
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    if !env.account_flag(asg.root_account_id, "lti_asset_processor_discussions").await?
        || !active_processors(env, asg.id, None, "LtiAssetProcessorContributionNotice").await?
    {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let mut assets = Vec::new();
    for (version, message, file) in entries {
        let locator = AssetLocator::Entry(version);
        if !rows::asset_has_checksum(env.pool, sub.id, locator).await? {
            assets.push(Asset(locator, STANDARD.encode(Sha256::digest(message.as_bytes()))));
        }
        if let Some(id) = file && let Some(att) = files_store::attachment_by_id(env.pool, id).await?
            && let Some(asset) = file_asset(env, sub.id, &att).await?
        {
            assets.push(asset);
        }
    }
    save(env, asg, sub.id, assets).await
}
