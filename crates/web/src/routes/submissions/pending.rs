//! `FilesController#create_pending` for the intents that tie an upload to an
//! assignment or a discussion (`submit`, `attach_discussion_file`) and the
//! temporary-file intents (`submissions_zip_upload`, ...).

use axum::response::Response;
use canvas_core::id::GlobalId;
use canvas_db::submissions_grading as sg;
use canvas_db::submissions_rows as sdb;
use canvas_policy::coursework_facts::{CourseworkScope, DiscussionEntry, DiscussionTopic, TopicContext};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};

use super::SubPerm;
use crate::api::{Call, Fallback, Params};
use crate::file_store::{self, LocalStore, PreflightOpts};
use crate::routes::courses::unauthorized;

/// The context `attachment[context_code]` resolved to.
pub(crate) struct PendingContext {
    pub context_type: &'static str,
    pub context_id: i64,
    pub root_account_id: i64,
    pub usage_rights_required: bool,
}

/// What `create_pending` does with an intent.
pub(crate) enum Pending {
    /// handled here
    Done(Response),
    /// the plain upload path (`context.attachments.temp_record` `:create`, unfiled folder)
    Upload { check_quota: bool, temporary: bool },
}

/// `Context.find_asset_by_asset_string`, for the one asset type these intents use.
/// `Ok(None)` is a string Rails can't resolve (the discussions UI sends "undefined").
async fn find_assignment(call: &Call, raw: &str) -> Result<Option<sg::PendingAssetAssignment>, Fallback> {
    let Some((kind, id)) = raw.rsplit_once('_') else {
        return Ok(None);
    };
    if kind != "assignment" {
        return if id.bytes().all(|b| b.is_ascii_digit()) && !id.is_empty() {
            Err(Fallback("create_pending non-assignment asset_string"))
        } else {
            Ok(None)
        };
    }
    let Some(gid) = GlobalId::parse(id) else {
        return Ok(None);
    };
    if gid.shard() != 0 {
        return Err(Fallback("cross-shard asset_string"));
    }
    Ok(sg::pending_asset_assignment(call.ctx.app.db.default_pool(), gid.0).await?)
}

/// Handles a `create_pending` intent, or says how the caller's upload path should run it.
pub(crate) async fn create_pending_intent(
    call: &Call,
    store: &LocalStore,
    ctx: &PendingContext,
    viewer: i64,
    intent: Option<&str>,
    asset_string: Option<&str>,
    params: &Params,
) -> Result<Pending, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    // `@asset = find_asset_by_asset_string(asset_string, @context)`
    let mut asset = None;
    if let Some(raw) = asset_string {
        if let Some(a) = find_assignment(call, raw).await? {
            let in_context = ctx.context_type == "Course" && a.context_type == "Course" && a.context_id == ctx.context_id;
            if in_context {
                asset = Some(a);
            } else if intent == Some("submit") && a.submission_types.as_deref() == Some("discussion_topic") {
                // the Discussions Redesign lookup without a context
                asset = Some(a);
            }
        }
    }
    let user_id = Some(viewer);
    let preflight = |context_type: &'static str, context_id: i64, folder: Option<i64>, check_quota: bool, temporary: bool| {
        PreflightOpts {
            context_type,
            context_id,
            root_account_id: ctx.root_account_id,
            user_id,
            default_folder_id: folder,
            check_quota,
            temporary,
            file_param: None,
            usage_rights_required: false,
        }
    };

    match (intent, asset) {
        (None | Some("upload"), _) => Ok(Pending::Upload { check_quota: true, temporary: false }),
        (Some("comment"), Some(_)) => Err(Fallback("create_pending comment intent")),
        (Some("message"), _) => Err(Fallback("create_pending message intent")),
        (Some("submit"), Some(a)) if a.submission_types.as_deref() == Some("discussion_topic") => {
            // `discussion_entries.temp_record` `:attach`; context stays as sent
            let Some(topic_id) = a.topic_id else {
                return Err(Fallback("create_pending graded discussion without topic"));
            };
            if ctx.context_type != "User" || ctx.context_id != viewer {
                return Err(Fallback("create_pending discussion submit for another context"));
            }
            let mut perm = SubPerm::load(
                call,
                &GroupScope {
                    users: vec![UserId(viewer)],
                    courses: vec![CourseId(a.context_id)],
                    ..GroupScope::default()
                },
                &CourseworkScope {
                    assignments: vec![a.id],
                    discussion_topics: vec![topic_id],
                    ..CourseworkScope::default()
                },
                None,
            )
            .await?;
            if !perm.facts.coursework.discussion_topics.contains_key(&topic_id) {
                return Err(Fallback("create_pending discussion topic not loaded"));
            }
            let entry = DiscussionEntry {
                id: 0,
                discussion_topic_id: topic_id,
                user_id: None,
                workflow_state: "active".into(),
            };
            if !perm.ask(|p| p.grants(&entry, Some(UserId(viewer)), "attach")).await? {
                return Ok(Pending::Done(unauthorized(call)));
            }
            // `user.submissions_folder(asset.context)`
            let name = sdb::course_name(pool, a.context_id).await?.unwrap_or_else(|| "Course".into());
            let folder =
                sdb::ensure_user_submissions_folder(pool, viewer, a.context_id, &name, ctx.root_account_id, now).await?;
            let opts = preflight("User", viewer, folder, false, false);
            Ok(Pending::Done(file_store::preflight(call, store, &opts, Some(params)).await?.response))
        }
        (Some("submit"), Some(a)) => {
            if a.group_category_id.is_some() {
                return Err(Fallback("create_pending group assignment submit"));
            }
            // `allow_google_docs_submission?` ? `:submit` : `:nothing` (granted to no one)
            let online_upload = a
                .submission_types
                .as_deref()
                .is_some_and(|t| t.split(',').any(|t| t.trim() == "online_upload"));
            let mut perm = SubPerm::load(
                call,
                &GroupScope {
                    users: vec![UserId(viewer)],
                    courses: vec![CourseId(a.context_id)],
                    ..GroupScope::default()
                },
                &CourseworkScope {
                    assignments: vec![a.id],
                    ..CourseworkScope::default()
                },
                None,
            )
            .await?;
            let can_submit = online_upload
                && perm
                    .ask(|p| {
                        p.facts
                            .coursework
                            .assignments
                            .get(&a.id)
                            .is_some_and(|pa| p.grants(pa, Some(UserId(viewer)), "submit"))
                    })
                    .await?;
            if !can_submit {
                return Ok(Pending::Done(unauthorized(call)));
            }
            let name = sdb::course_name(pool, a.context_id).await?.unwrap_or_else(|| "Course".into());
            let folder =
                sdb::ensure_user_submissions_folder(pool, viewer, a.context_id, &name, a.root_account_id, now).await?;
            let opts = PreflightOpts {
                root_account_id: a.root_account_id,
                ..preflight("User", viewer, folder, false, false)
            };
            Ok(Pending::Done(file_store::preflight(call, store, &opts, Some(params)).await?.response))
        }
        (Some("attach_discussion_file"), _) => {
            // `context.discussion_topics.temp_record` `:attach`
            if ctx.context_type != "Course" {
                return Err(Fallback("create_pending attach_discussion_file outside a course"));
            }
            let mut perm = SubPerm::load(
                call,
                &GroupScope {
                    users: vec![UserId(viewer)],
                    courses: vec![CourseId(ctx.context_id)],
                    ..GroupScope::default()
                },
                &CourseworkScope::default(),
                None,
            )
            .await?;
            let topic = DiscussionTopic {
                id: 0,
                context: TopicContext::Course(CourseId(ctx.context_id)),
                is_announcement: false,
                user_id: None,
                workflow_state: "active".into(),
                delayed_post_at: None,
                unlock_at: None,
                lock_at: None,
                locked: false,
                could_be_locked: false,
                assignment_id: None,
                root_topic_id: None,
                group_category_id: None,
                allow_rating: false,
                only_graders_can_rate: false,
                is_section_specific: false,
                only_visible_to_overrides: false,
                // only `reply` reads these, and nothing asks it here
                threaded_or_has_replies: false,
                has_checkpoints: false,
            };
            if !perm.ask(|p| p.grants(&topic, Some(UserId(viewer)), "attach")).await? {
                return Ok(Pending::Done(unauthorized(call)));
            }
            let opts = PreflightOpts {
                usage_rights_required: ctx.usage_rights_required,
                ..preflight("Course", ctx.context_id, None, true, false)
            };
            Ok(Pending::Done(file_store::preflight(call, store, &opts, Some(params)).await?.response))
        }
        // `context.attachments.temp_record` `:create`; other intents skip the quota
        // and are temporary, except `comment`/`submit` without an assignment
        (Some(i), _) => Ok(Pending::Upload {
            check_quota: false,
            temporary: !matches!(i, "message" | "attach_discussion_file" | "upload"),
        }),
    }
}
