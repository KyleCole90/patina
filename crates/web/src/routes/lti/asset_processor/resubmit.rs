//! Lti::AssetProcessorNotifier and the discussion contribution notifier.
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::{Engine, engine::general_purpose::STANDARD};
use canvas_db::{files_store, lti_ags::{self as rows, ApAssignmentCtx, ApSubmissionRow, AssetLocator}};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::super::{Env, crypto, notice_handlers, service_gates};
use canvas_db::PgPool;
use notice_handlers::delivery::{Contribution, Delivery};
use canvas_flags::{Env as FlagEnv, Target};
use chrono::NaiveDateTime;
use crate::AppState;
use crate::api::{Fallback, raised};
use crate::file_store::{LocalStore, resolve_storage_location};

async fn historical(env: &Notifier<'_>, mut sub: ApSubmissionRow, attempt: i32) -> Result<Option<ApSubmissionRow>, Fallback> {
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

async fn original(env: &Notifier<'_>, assignment: i64, sub: ApSubmissionRow) -> Result<Option<ApSubmissionRow>, Fallback> {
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

/// Which processors a notice goes to: one processor, or one tool's.
#[derive(Clone, Copy, Default)]
struct Only {
    processor: Option<i64>,
    tool: Option<i64>,
}

/// An active processor always creates assets, even without a subscribed handler.
type Handlers = Vec<(i64, rows::SupportNoticeHandler)>;

async fn active_processors(env: &Notifier<'_>, assignment: i64, only: Only, notice: &str) -> Result<Option<Handlers>, Fallback> {
    let mut aps: Vec<_> = rows::list_support_processors(env.pool, assignment).await?.into_iter()
        .filter(|ap| ap.workflow_state == "active" && only.processor.is_none_or(|id| id == ap.id)
            && only.tool.is_none_or(|id| id == ap.context_external_tool_id))
        .collect();
    if aps.is_empty() {
        return Ok(None);
    }
    aps.sort_by_key(|ap| ap.id);
    let ids: Vec<_> = aps.iter().map(|ap| ap.context_external_tool_id).collect();
    let handlers = rows::list_support_notice_handlers(env.pool, &ids).await?;
    let mut handled = Vec::new();
    for ap in aps {
        for h in &handlers {
            if h.context_external_tool_id == ap.context_external_tool_id && h.workflow_state == "active" && h.notice_type == notice {
                handled.push((ap.id, h.clone()));
            }
        }
    }
    Ok(Some(handled))
}

struct Asset(AssetLocator, String);

async fn file_asset(env: &Notifier<'_>, submission: i64, att: &files_store::AttachmentRow) -> Result<Option<Asset>, Fallback> {
    let locator = AssetLocator::File(att.id);
    if rows::asset_has_checksum(env.pool, submission, locator).await? { return Ok(None); }
    let store = LocalStore::from_env(env.test_mode)?;
    let (id, name) = resolve_storage_location(env.pool, att).await?.ok_or_else(|| Fallback::nil_method("split"))?;
    let bytes = store.read(id, &name).map_err(|_| Fallback::raised("Errno::ENOENT",
        format!("No such file or directory @ rb_sysopen - {}", store.rails_full_filename(id, &name))))?;
    Ok(Some(Asset(locator, STANDARD.encode(Sha256::digest(bytes)))))
}

async fn save(env: &Notifier<'_>, assignment: &ApAssignmentCtx, submission: i64, assets: Vec<Asset>) -> Result<(), Fallback> {
    for Asset(locator, digest) in assets {
        rows::save_notice_asset(env.pool, submission, assignment.root_account_id, locator, &digest,
            &crypto::random_uuid_v4(), env.now).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// What the notifiers read: the request's pool, flags and time.
pub(crate) struct Notifier<'a> {
    pub pool: &'a PgPool,
    pub shard: i64,
    pub test_mode: bool,
    pub now: NaiveDateTime,
    app: &'a AppState,
    request_id: String,
    host: String,
    flags: FlagEnv<'a>,
}

impl<'a> Notifier<'a> {
    pub(crate) async fn new(app: &'a AppState, domain_root_account_id: Option<i64>, now: NaiveDateTime) -> Result<Self, Fallback> {
        let pool = app.db.default_pool();
        let site_admin = crate::site_admin::id_at(app, now).await?;
        Ok(Notifier {
            pool,
            shard: canvas_db::default_shard_id(pool).await?,
            test_mode: app.test_mode,
            now,
            app,
            request_id: "MISSING".into(),
            host: crate::routes::files::default_canvas_host(),
            flags: FlagEnv {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: domain_root_account_id,
                local: app.test_mode,
            },
        })
    }

    pub(crate) async fn for_ctx(ctx: &'a crate::ctx::Ctx) -> Result<Self, Fallback> {
        let mut n = Self::new(&ctx.app, Some(ctx.domain_root_account.id), ctx.clock.now().naive_utc()).await?;
        n.request_id = ctx.request_id();
        if let Some(host) = &ctx.test_host { n.host.clone_from(host); }
        Ok(n)
    }

    pub(crate) async fn for_service(call: &'a super::super::ims_services::ServiceCall, root_account_id: i64) -> Result<Self, Fallback> {
        let mut n = Self::new(&call.app, call.domain_root_account_id.or(Some(root_account_id)), call.clock.now().naive_utc()).await?;
        if let Some(id) = &call.request_id { n.request_id.clone_from(id); }
        Ok(n)
    }

    /// `root_account.feature_enabled?(flag)`
    async fn flag(&self, account: i64, flag: &str) -> Result<bool, Fallback> {
        let target = Target::account(&self.flags, account).await?;
        Ok(self.flags.feature_enabled(&target, flag).await?)
    }

    fn production(&self) -> bool {
        crate::dynamic_settings::rails_env(self.test_mode) == "production"
    }

    async fn enqueue(&self, method: canvas_jobs::ruby::PerformableMethod) -> Result<(), Fallback> {
        use canvas_jobs::ruby::{self, RubyJob, RubyOptions};
        let opts = RubyOptions { shard_id: ruby::shard_id_from_default(self.shard), ..RubyOptions::default() };
        let mut conn = self.pool.acquire().await?;
        ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(method), &opts, self.now).await.map_err(Fallback::after_write)?;
        Ok(())
    }
}

fn record(class: &str, id: i64) -> canvas_jobs::ruby::RubyValue {
    canvas_jobs::ruby::RubyValue::ActiveRecord { class: class.into(), id }
}

/// Parse a configured JWK before the caller starts writing. With no
/// key, Rails raises only when building a notice after saving its assets.
pub(crate) async fn delivery_precheck(n: &Notifier<'_>, assignment: i64) -> Result<(), Fallback> {
    let handlers = active_processors(n, assignment, Only::default(), "LtiAssetProcessorSubmissionNotice").await?;
    if handlers.is_some_and(|h| !h.is_empty())
        && let Some(raw) = super::super::authorize::present_key_raw(n.pool, n.test_mode).await
    {
        serde_json::from_str::<serde_json::Value>(&raw).map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?;
    }
    Ok(())
}

/// `Lti::AssetProcessorNotifier.delay_if_production.notify_asset_processors(primary_homework)`
/// at the end of `submit_homework`.
pub(crate) async fn notify_submission(n: &Notifier<'_>, assignment: i64, submission: i64) -> Result<(), Fallback> {
    if n.production() {
        return n.enqueue(canvas_jobs::ruby::PerformableMethod::on_class("Lti::AssetProcessorNotifier", "notify_asset_processors")
            .arg(record("Submission", submission))).await;
    }
    let Some(asg) = rows::find_ap_assignment(n.pool, assignment).await? else { return Ok(()) };
    let Some(sub) = rows::find_ap_submission(n.pool, submission).await? else { return Ok(()) };
    // `asset_processor_compatible?`
    if !matches!(sub.submission_type.as_deref(), Some("online_upload" | "online_text_entry"))
        || !n.flag(asg.root_account_id, "lti_asset_processor").await?
    {
        return Ok(());
    }
    notify(n, &asg, Only::default(), sub).await
}

/// [`notify_submission`] for a caller holding the request's `Ctx`.
pub(crate) async fn notify_submission_ctx(ctx: &crate::ctx::Ctx, assignment: i64, submission: i64) -> Result<(), Fallback> {
    notify_submission(&Notifier::for_ctx(ctx).await?, assignment, submission).await
}

/// [`notify_entry`] for a caller holding the request's `Ctx`.
pub(crate) async fn notify_entry_ctx(ctx: &crate::ctx::Ctx, save_: EntrySave) -> Result<(), Fallback> {
    if save_.assignment.is_none() { return Ok(()) }
    notify_entry(&Notifier::for_ctx(ctx).await?, save_).await
}

/// Before the first write of an entry save that notifies (a new entry, or
/// a change to its message, workflow_state or attachment). Rails sends the
/// contribution notice from `after_save`, inside the save's transaction:
/// a handled notice that can't be signed rolls the whole save back, so
/// raise here. Production enqueues the notice instead.
pub(crate) async fn entry_precheck_ctx(
    ctx: &crate::ctx::Ctx, assignment: Option<i64>, root_account: i64, current_user: Option<i64>,
) -> Result<(), Fallback> {
    let Some(assignment) = assignment else { return Ok(()) };
    let n = Notifier::for_ctx(ctx).await?;
    if n.production() || current_user.is_none()
        || !n.flag(root_account, "lti_asset_processor_discussions").await?
        || !n.flag(root_account, "lti_asset_processor").await?
    {
        return Ok(());
    }
    let Some(asg) = rows::find_ap_assignment(n.pool, assignment).await? else { return Ok(()) };
    if !is_discussion(&n, &asg).await? {
        return Ok(());
    }
    match active_processors(&n, asg.id, Only::default(), "LtiAssetProcessorContributionNotice").await? {
        Some(h) if !h.is_empty() && super::super::authorize::present_key_raw(n.pool, n.test_mode).await.is_none() =>
            Err(notice_handlers::unsigned_notice()),
        _ => Ok(()),
    }
}

/// `notify_asset_processors(submission, asset_processor)` after
/// `asset_processor_compatible?`'s flag passed.
async fn notify(n: &Notifier<'_>, asg: &ApAssignmentCtx, only: Only, sub: ApSubmissionRow) -> Result<(), Fallback> {
    let kind = sub.submission_type.as_deref();
    if is_discussion(n, asg).await? || !matches!(kind, Some("online_upload" | "online_text_entry")) {
        return Ok(());
    }
    let Some(handled) = active_processors(n, asg.id, only, "LtiAssetProcessorSubmissionNotice").await? else { return Ok(()) };
    let mut assets = Vec::new();
    // `return if lti_assets.empty?`: the found or created assets
    let mut visible_files = Vec::new();
    let mut any = kind == Some("online_text_entry");
    if kind == Some("online_text_entry") {
        let locator = AssetLocator::Text(sub.attempt.unwrap_or_default());
        if !rows::asset_has_checksum(n.pool, sub.id, locator).await? {
            let body = sub.body.as_ref().ok_or_else(|| Fallback::raised("TypeError", "no implicit conversion of nil into String".into()))?;
            assets.push(Asset(locator, STANDARD.encode(Sha256::digest(body.as_bytes()))));
        }
    } else {
        for att in files_store::attachments_by_ids(n.pool, &attachments(&sub, n.shard)).await? {
            let visible = match (att.context_type.as_deref(), att.context_id) {
                (Some("User"), id) => id == Some(sub.user_id) || att.user_id == Some(sub.user_id),
                (Some("Group"), Some(id)) => Some(id) == sub.group_id || canvas_db::lti_rows::is_group_member(n.pool, id, sub.user_id).await?,
                (Some("Assignment"), Some(id)) => id == asg.id && att.workflow_state.as_deref() == Some("available"),
                _ => false,
            };
            any |= visible;
            if visible { visible_files.push(att.id); }
            if visible && let Some(asset) = file_asset(n, sub.id, &att).await? { assets.push(asset); }
        }
    }
    save(n, asg, sub.id, assets).await?;
    if !any { return Ok(()) }
    deliver(n, asg, handled, Some(&sub), &[], &visible_files).await
}

/// A notifier's error after the caller's write. A Ruby exception it
/// raised has been noted already and keeps its report.
pub(crate) fn after_notify(f: Fallback) -> Fallback {
    if f.0 == Fallback::RAISED.0 || f.0 == Fallback::AFTER_WRITE.0 { f } else { Fallback::after_write(f) }
}

async fn deliver(
    n: &Notifier<'_>, asg: &ApAssignmentCtx, handlers: Handlers, sub: Option<&ApSubmissionRow>,
    entries: &[Contribution], files: &[i64],
) -> Result<(), Fallback> {
    let delivery = Delivery {
        app: n.app, pool: n.pool, now: n.now, shard: n.shard, request_id: &n.request_id, host: &n.host,
    };
    for (processor, handler) in handlers {
        delivery.assets(processor, &handler, asg, sub, entries, files).await.map_err(Fallback::after_write)?;
    }
    Ok(())
}

/// `assignment.discussion_topic?`
async fn is_discussion(n: &Notifier<'_>, asg: &ApAssignmentCtx) -> Result<bool, Fallback> {
    Ok(asg.submission_types.as_deref() == Some("discussion_topic")
        && rows::find_discussion_topic_for_assignment(n.pool, asg.id).await?.is_some())
}

pub(super) async fn submission(
    env: &Env<'_>, asg: &ApAssignmentCtx, processor: i64, sub: ApSubmissionRow, attempt: i32,
) -> Result<Response, Fallback> {
    let n = Notifier::for_ctx(&env.call.ctx).await?;
    let version = if attempt > 0 {
        historical(&n, sub.clone(), attempt).await?.unwrap_or(sub)
    } else { sub };
    let Some(sub) = original(&n, asg.id, version).await? else {
        return Ok(env.call.enc.render(StatusCode::NOT_FOUND, json!({"errors":{
            "error_code":"groupmate_submission_not_found", "message":"Groupmate submission could not be found"
        }})));
    };
    notify(&n, asg, Only { processor: Some(processor), tool: None }, sub).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DiscussionEntry#send_lti_asset_processor_notification` for a saved
/// entry whose message, workflow_state or attachment_id changed.
pub(crate) struct EntrySave {
    pub entry: i64,
    /// the entry's author
    pub user: Option<i64>,
    /// the topic's `assignment_id` (`graded?`)
    pub assignment: Option<i64>,
    pub root_account: i64,
    /// a delete notifies as the editor; any other save as the saving user
    pub deleted: bool,
    pub current_user: Option<i64>,
}

async fn notify_entry(n: &Notifier<'_>, save_: EntrySave) -> Result<(), Fallback> {
    let Some(assignment) = save_.assignment else { return Ok(()) };
    if !n.flag(save_.root_account, "lti_asset_processor_discussions").await?
        || !n.flag(save_.root_account, "lti_asset_processor").await?
    {
        return Ok(());
    }
    let sub = match save_.user {
        Some(user) => rows::find_ap_active_submission(n.pool, assignment, user).await?,
        None => None,
    };
    let Some(current_user) = save_.current_user else { return Ok(()) };
    let status = if save_.deleted { "Deleted" } else { "Submitted" };
    // `[discussion_entry_versions.first]`: the latest version, or nil
    let version = rows::latest_entry_version(n.pool, save_.entry).await?;
    if n.production() {
        use canvas_jobs::ruby::{PerformableMethod, RubyValue as R};
        let version = version.map_or(R::Nil, |(id, _, _)| record("DiscussionEntryVersion", id));
        return n.enqueue(PerformableMethod::on_class("Lti::AssetProcessorDiscussionNotifier", "notify_asset_processors_of_discussion")
            .kwarg("assignment", record("Assignment", assignment))
            .kwarg("submission", sub.as_ref().map_or(R::Nil, |s| record("Submission", s.id)))
            .kwarg("discussion_entry_versions", R::Array(vec![version]))
            .kwarg("contribution_status", R::Str(status.into()))
            .kwarg("current_user", record("User", current_user))).await;
    }
    let Some(version) = version else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'root_account' for nil".into()));
    };
    let Some(asg) = rows::find_ap_assignment(n.pool, assignment).await? else {
        return Err(Fallback::raised("NoMethodError", "undefined method 'discussion_topic?' for nil".into()));
    };
    notify_versions(n, &asg, sub, version, None, status, Some(current_user)).await
}

/// `SupportHelpers::AssetProcessorNoticeResubmission#fix` for an assignment
/// or a course: every active submission's primary copy, by id.
pub(crate) async fn bulk_resubmit(n: &Notifier<'_>, assignment: Option<i64>, course: Option<i64>, tool: Option<i64>) -> Result<(), Fallback> {
    let mut assignments = std::collections::HashMap::new();
    for (asg_id, sub) in rows::resubmit_submissions(n.pool, assignment, course).await? {
        if sub.group_id.is_some() && sub.real_submitter_id != Some(sub.user_id) { continue }
        if !assignments.contains_key(&asg_id) {
            let asg = rows::find_ap_assignment(n.pool, asg_id).await?.ok_or(Fallback::AFTER_WRITE)?;
            let on = n.flag(asg.root_account_id, "lti_asset_processor").await?;
            assignments.insert(asg_id, (asg, on));
        }
        let (asg, on) = &assignments[&asg_id];
        // `asset_processor_compatible?`
        if !*on || !matches!(sub.submission_type.as_deref(), Some("online_upload" | "online_text_entry")) { continue }
        notify(n, asg, Only { processor: None, tool }, sub).await.map_err(after_notify)?;
    }
    Ok(())
}

/// `SupportHelpers::AssetProcessorDiscussionNoticeResubmission#fix` for a
/// graded topic or a course.
pub(crate) async fn bulk_resubmit_discussions(n: &Notifier<'_>, topic: Option<i64>, course: Option<i64>, tool: Option<i64>) -> Result<(), Fallback> {
    let topics = match (topic, course) {
        (Some(t), _) => rows::topic_assignments(n.pool, &[t]).await?,
        (None, Some(c)) => rows::course_processor_topics(n.pool, c).await?,
        (None, None) => Vec::new(),
    };
    for (topic, assignment) in topics {
        let Some(asg) = rows::find_ap_assignment(n.pool, assignment).await? else { continue };
        if !is_discussion(n, &asg).await?
            || !rows::list_support_processors(n.pool, asg.id).await?.iter()
                .any(|ap| ap.workflow_state == "active" && tool.is_none_or(|t| t == ap.context_external_tool_id))
        {
            continue;
        }
        for (version, user) in rows::topic_latest_versions(n.pool, topic).await? {
            let sub = rows::find_ap_active_submission(n.pool, asg.id, user).await?;
            notify_versions(n, &asg, sub, version, tool, "Submitted", Some(user)).await.map_err(after_notify)?;
        }
    }
    Ok(())
}

/// `notify_asset_processors_of_discussion` for one version, after the
/// production branch.
async fn notify_versions(
    n: &Notifier<'_>, asg: &ApAssignmentCtx, sub: Option<ApSubmissionRow>, version: (i64, String, Option<i64>), tool: Option<i64>,
    status: &'static str, actor: Option<i64>,
) -> Result<(), Fallback> {
    if !is_discussion(n, asg).await?
        || !n.flag(asg.root_account_id, "lti_asset_processor_discussions").await?
        // `asset_processor_for_discussions_compatible?`
        || (sub.is_some() && !n.flag(asg.root_account_id, "lti_asset_processor").await?)
    {
        return Ok(());
    }
    let Some(handled) = active_processors(n, asg.id, Only { processor: None, tool }, "LtiAssetProcessorContributionNotice").await? else {
        return Ok(());
    };
    // teacher comments have no submission and no assets
    let entry = Contribution { version: version.0, status, actor };
    if let Some(sub) = &sub {
        let assets = entry_assets(n, sub.id, [version]).await?;
        save(n, asg, sub.id, assets).await?;
    }
    deliver(n, asg, handled, sub.as_ref(), &[entry], &[]).await
}

async fn entry_assets(n: &Notifier<'_>, submission: i64, versions: impl IntoIterator<Item = (i64, String, Option<i64>)>) -> Result<Vec<Asset>, Fallback> {
    let mut assets = Vec::new();
    for (version, message, file) in versions {
        let locator = AssetLocator::Entry(version);
        if !rows::asset_has_checksum(n.pool, submission, locator).await? {
            assets.push(Asset(locator, STANDARD.encode(Sha256::digest(message.as_bytes()))));
        }
        if let Some(id) = file && let Some(att) = files_store::attachment_by_id(n.pool, id).await?
            && let Some(asset) = file_asset(n, submission, &att).await?
        {
            assets.push(asset);
        }
    }
    Ok(assets)
}

pub(super) async fn discussion(
    env: &Env<'_>, asg: &ApAssignmentCtx, topic: i64, sub: &ApSubmissionRow,
) -> Result<Response, Fallback> {
    let n = Notifier::for_ctx(&env.call.ctx).await?;
    let entries = rows::discussion_notice_versions(n.pool, topic, sub.user_id).await?;
    if entries.is_empty() { return Ok(StatusCode::NO_CONTENT.into_response()); }
    if n.production() {
        use canvas_jobs::ruby::{PerformableMethod, RubyValue as R};
        for batch in entries.chunks(100) {
            let versions = batch.iter().map(|(id, _, _)| record("DiscussionEntryVersion", *id)).collect();
            n.enqueue(PerformableMethod::on_class("Lti::AssetProcessorDiscussionNotifier", "notify_asset_processors_of_discussion")
                .kwarg("assignment", record("Assignment", asg.id))
                .kwarg("submission", record("Submission", sub.id))
                .kwarg("discussion_entry_versions", R::Array(versions))
                .kwarg("contribution_status", R::Str("Submitted".into()))
                .kwarg("current_user", record("User", sub.user_id))
                .kwarg("asset_processor", R::Nil)
                .kwarg("tool_id", R::Nil)).await?;
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    if !n.flag(asg.root_account_id, "lti_asset_processor_discussions").await? {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let Some(handled) = active_processors(&n, asg.id, Only::default(), "LtiAssetProcessorContributionNotice").await? else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let notices: Vec<_> = entries.iter().map(|v| Contribution { version: v.0, status: "Submitted", actor: Some(sub.user_id) }).collect();
    let assets = entry_assets(&n, sub.id, entries).await?;
    save(&n, asg, sub.id, assets).await?;
    deliver(&n, asg, handled, Some(sub), &notices, &[]).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
