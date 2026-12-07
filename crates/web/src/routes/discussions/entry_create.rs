//! `DiscussionTopicsApiController#add_entry` / `#add_reply` writes: `build_entry` +
//! `save_entry` for a plain-message entry, with the `DiscussionEntry` save callbacks
//! (participants, stream item, materialized view job, graded submission attachments)
//! the GraphQL `CreateDiscussionEntry` port runs.

use axum::http::StatusCode;
use canvas_db::discussions_uploads as du;
use canvas_db::files_store as fdb;
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_wave7 as gw7;
use canvas_db::graphql_wave10 as gw10;
use canvas_db::graphql_w12_writes as gw12;
use canvas_db::submissions_grading as sg;
use canvas_policy::coursework_facts::{CourseworkScope, DiscussionEntry as PolicyEntry};
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::UserId;
use canvas_serializers::discussion::EntryArgs;

use super::super::courses::{Outcome, unauthorized};
use super::{DiscPerm, ResolvedContext, context_base_scope, context_can};
use crate::api::{Call, Fallback};
use crate::file_store::{self, LocalStore, UploadedFile};
use crate::routes::graphql::{build_topic_stream_item_yaml_ext, compute_subscription_hold};

/// The entry being replied to by `add_reply`.
pub(crate) struct Parent {
    pub id: i64,
}

pub(crate) async fn create_entry(
    call: &Call,
    ctx: &ResolvedContext,
    topic_id: i64,
    parent: Option<Parent>,
    me: i64,
    upload: Option<UploadedFile>,
) -> Outcome {
    let raw = call.params.get("message").unwrap_or("");
    let entry_id = match save_entry(call, ctx, topic_id, parent, me, upload, raw).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let eargs = EntryArgs {
        context: ctx.kind(),
        include_user_name: true,
        include_subentries: false,
        include_display_user: true,
        include_read_state: true,
        placeholder_host: false,
        no_avatar_fallback: false,
    };
    let out = super::entries::serialize_entries(call, ctx, &[entry_id], eargs)
        .await
        .map_err(Fallback::after_write)?
        .pop()
        .ok_or(Fallback::AFTER_WRITE)?;
    Ok(call.enc.render(StatusCode::CREATED, out))
}

/// The authorization and every write of a new entry with the raw `message`
/// HTML: the new entry's id, or the response that refused or rejected it.
pub(crate) async fn save_entry(
    call: &Call,
    ctx: &ResolvedContext,
    topic_id: i64,
    parent: Option<Parent>,
    me: i64,
    upload: Option<UploadedFile>,
    raw: &str,
) -> Result<Result<i64, axum::response::Response>, Fallback> {
    if call.params.has("attachment") {
        return Err(Fallback("discussion_entry#add_entry attachment"));
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let Some(topic) = gdisc::find_topic(pool, topic_id).await? else {
        return Err(Fallback("discussion_entry#add_entry topic row"));
    };

    // `authorized_action(@entry, @current_user, :create)` on the unsaved entry
    let mut cw_topics = vec![topic.id];
    cw_topics.extend(topic.root_topic_id);
    let root_assignment = match topic.root_topic_id {
        Some(rt) => gdisc::find_topic(pool, rt).await?.and_then(|t| t.assignment_id),
        None => None,
    };
    let assignment_id = topic.assignment_id.or(root_assignment);
    let gscope = context_base_scope(ctx, Some(me));
    let cw = CourseworkScope {
        discussion_topics: cw_topics,
        assignments: assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(call, &gscope, &cw, &FilesScope::default()).await?;
    let (can_create, is_student, can_attach) = perm
        .ask(|p| {
            let draft = PolicyEntry {
                id: 0,
                discussion_topic_id: topic.id,
                user_id: Some(UserId(me)),
                workflow_state: "active".into(),
            };
            let stud = match ctx {
                ResolvedContext::Course(_) => context_can(p, ctx, Some(UserId(me)), "participate_as_student"),
                ResolvedContext::Group(_) => false,
            };
            (p.grants(&draft, Some(UserId(me)), "create"), stud, p.grants(&draft, Some(UserId(me)), "attach"))
        })
        .await?;
    if !can_create {
        return Ok(Err(unauthorized(call)));
    }

    let disc_type = topic.discussion_type.as_deref().unwrap_or("not_threaded");
    if disc_type == "flat" || (disc_type != "threaded" && parent.is_some()) {
        return Err(Fallback("discussion_entry#add_entry topic discussion_type"));
    }
    let (root_entry_id, depth) = match &parent {
        Some(p) => {
            let Some((pid, proot, pdepth)) = gw7::find_entry_for_parent(pool, topic.id, p.id).await? else {
                return Err(Fallback("discussion_entry#add_reply parent row"));
            };
            let d = pdepth.unwrap_or(0) + 1;
            if d > 50 {
                // `validate_depth` fails the save: `render json: @entry.errors`
                if call.params.has("attachment") {
                    return Err(Fallback("discussion_entry#add_reply max depth"));
                }
                return Ok(Err(call.enc.render(
                    axum::http::StatusCode::BAD_REQUEST,
                    serde_json::json!({ "errors": { "base": [{
                        "attribute": null,
                        "message": "Maximum entry depth reached",
                        "type": "Maximum entry depth reached",
                    }] } }),
                )));
            }
            (Some(proot.unwrap_or(pid)), d)
        }
        None => (None, 1),
    };

    // `process_incoming_html_content`, then `DiscussionEntry`'s sanitize on save, which
    // strips `id` attributes; `parse_and_create_mentions` scans `[data-mention]`.
    let lower = raw.to_ascii_lowercase();
    if raw.contains('@') || lower.contains("data-mention") || lower.contains("id=") {
        return Err(Fallback("discussion_entry#add_entry html sanitize or mentions"));
    }
    let message = super::topics::sanitize_topic_message_html(call, raw, super::topics::ENTRY_MESSAGE_MAX_CHARS).await?;
    let ucreq = crate::user_content::Req::from(call);
    let (ctx_type, ctx_id) = match ctx {
        ResolvedContext::Course(c) => ("Course", c.id),
        ResolvedContext::Group(g) => ("Group", g.id),
    };
    let associations = crate::user_content::plan_associations(
        &ucreq,
        Some(&message),
        &crate::user_content::Owner {
            class: "DiscussionEntry",
            id: None,
            context: Some((ctx_type, ctx_id)),
            root_account_id: Some(topic.root_account_id),
            concern: None,
        },
        Some(me),
    )
    .await?;

    // Graded topics: students with an active `discussion_topic` submission only sync
    // `attachment_ids`; a first submission (`ensure_submission`) isn't ported.
    let mut graded_sub: Option<(i64, Option<String>)> = None;
    let mut first_submission: Option<i64> = None;
    if let Some(aid) = assignment_id {
        if gdisc::assignment_has_lti_asset_processors(pool, aid).await? {
            return Err(Fallback("discussion_entry#add_entry lti asset processor"));
        }
        let Some(asgn) = gw7::find_graded_topic_assignment(pool, aid).await? else {
            return Err(Fallback("discussion_entry#add_entry graded topic"));
        };
        if asgn.has_sub_assignments {
            return Err(Fallback("discussion_entry#add_entry graded checkpoints"));
        }
        // Overrides only shape a student's submission due dates, which
        // `SubmissionLifecycleManager` already wrote on the row a first entry submits;
        // an instructor's entry submits nothing
        let differentiated = asgn.only_visible_to_overrides || gw7::has_active_overrides_for_assignment(pool, aid).await?;
        if differentiated && is_student && gw7::find_active_submission_for_user(pool, aid, me).await?.is_none() {
            return Err(Fallback("discussion_entry#add_entry graded overrides without submission"));
        }
        if is_student {
            if asgn.group_category_id.is_some() || topic.root_topic_id.is_some() {
                return Err(Fallback("discussion_entry#add_entry graded topic"));
            }
            match gw7::find_active_submission_for_user(pool, aid, me).await? {
                Some((sid, Some(st), ws, att)) if st == "discussion_topic" && ws != "unsubmitted" => {
                    graded_sub = Some((sid, att));
                }
                // `ensure_particular_submission`: the first entry submits.
                _ => {
                    if gw12::user_entry_stats(pool, topic.id, me).await?.1 {
                        return Err(Fallback("discussion_entry#add_entry graded topic attachments"));
                    }
                    let meta = sg::load_assignment_submit_meta(pool, aid)
                        .await?
                        .ok_or(Fallback("discussion_entry#add_entry graded topic"))?;
                    if meta.turnitin_enabled || meta.has_tool_lookup || meta.has_asset_processors {
                        return Err(Fallback("discussion_entry#add_entry graded topic plagiarism"));
                    }
                    first_submission = Some(aid);
                }
            }
        }
    }
    // `context_module_action_later` (inline outside production):
    // `topic.context_module_action(user, :contributed)` on the topic's and its
    // assignment's module items, after the entry's submit
    let mut module_contents = vec![("DiscussionTopic", topic.id)];
    module_contents.extend(topic.assignment_id.map(|a| ("Assignment", a)));
    let module_tags = canvas_db::discussions_store::context_module_tags_for_contents(pool, &module_contents).await?;
    let mut tag_topics = vec![topic.id];
    tag_topics.extend(topic.root_topic_id);
    let module_course = match ctx {
        ResolvedContext::Course(c) if topic.root_topic_id.is_none() && module_tags.len() <= 1 => Some(c.id),
        _ => None,
    };
    if module_course.is_none() && gw7::has_context_module_tags_for_topics(pool, &tag_topics).await? {
        return Err(Fallback("discussion_entry#add_entry module tag"));
    }
    if module_course.is_none() && !module_tags.is_empty() {
        return Err(Fallback("discussion_entry#add_entry module tag"));
    }
    let broadcast = crate::notifications::plan_entry(
        pool,
        &crate::notifications::EntryFacts {
            topic_id: topic.id,
            topic_user_id: topic.user_id,
            title: topic.title.as_deref().unwrap_or(""),
            is_announcement: topic.is_announcement(),
            anonymous: topic.anonymous_state.is_some(),
            context_type: ctx_type,
            context_id: ctx_id,
            graded: assignment_id.is_some(),
            root_account_id: topic.root_account_id,
            author: me,
            message: &message,
        },
    )
    .await?;
    if canvas_db::discussions_store::find_materialized_view(pool, topic.id).await?.is_none() {
        return Err(Fallback("discussion_entry#add_entry missing materialized view"));
    }

    // `DiscussionEntry#create_stream_item` for a top-level entry on a recent topic
    let (course, group) = match ctx {
        ResolvedContext::Course(c) => (gdisc::find_course_meta(pool, c.id).await?, None),
        ResolvedContext::Group(g) => (
            if g.context_type == "Course" { gdisc::find_course_meta(pool, g.context_id).await? } else { None },
            gdisc::find_group_context(pool, g.id).await?,
        ),
    };
    let stream_recipients: Option<Vec<i64>> = if root_entry_id.is_none() {
        if topic.workflow_state != "active"
            || (now - topic.created_at).num_days() >= 14
            || topic.delayed_post_at.is_some_and(|d| d > now)
            || topic.unlock_at.is_some_and(|d| d > now)
            || topic.lock_at.is_some_and(|d| d < now)
            || gw7::has_active_overrides_for_topic(pool, topic.id).await?
        {
            return Err(Fallback("discussion_entry#add_entry complex stream item"));
        }
        let mut recips = match ctx {
            ResolvedContext::Course(_) => {
                let c = course.as_ref().ok_or(Fallback::NOT_FOUND)?;
                if c.workflow_state != "available" || c.conclude_at.is_some_and(|d| d < now) {
                    return Err(Fallback("discussion_entry#add_entry inactive course stream"));
                }
                let base = gw7::active_course_participant_ids(pool, c.id, now).await?;
                if topic.is_section_specific {
                    let sids = gw7::topic_section_visibility_ids(pool, topic.id).await?;
                    gw10::filter_users_with_section_visibility(pool, c.id, &sids, &base).await?
                } else {
                    base
                }
            }
            ResolvedContext::Group(_) => {
                let g = group.as_ref().ok_or(Fallback("discussion_entry#add_entry group row"))?;
                if topic.is_section_specific || g.workflow_state != "available" {
                    return Err(Fallback("discussion_entry#add_entry complex stream item"));
                }
                if let Some(c) = &course {
                    if c.workflow_state != "available" || c.conclude_at.is_some_and(|d| d < now) {
                        return Err(Fallback("discussion_entry#add_entry inactive course stream"));
                    }
                }
                gw7::active_group_participant_ids(pool, g.id, course.as_ref().map(|c| c.id), now).await?
            }
        };
        recips.extend(topic.user_id);
        recips.sort_unstable();
        recips.dedup();
        Some(recips)
    } else {
        None
    };
    super::check_utc_user_and_root(call).await?;
    // `has_attachment`: a non-empty file the user may `:attach`
    let upload = match upload.filter(|f| !f.bytes.is_empty() && can_attach) {
        Some(f) => Some(plan_upload(call, f, assignment_id)?),
        None => None,
    };

    let entry_id = gw7::insert_discussion_entry(
        pool,
        &gw7::CreateEntryInput {
            topic_id: topic.id,
            root_topic_id: topic.root_topic_id,
            user_id: me,
            root_account_id: topic.root_account_id,
            message: &message,
            parent_id: parent.as_ref().map(|p| p.id),
            root_entry_id,
            depth,
            attachment_id: None,
            quoted_entry_id: None,
            is_anonymous_author: false,
            update_last_reply_at: topic.last_reply_at.is_none_or(|lr| (now - lr).num_seconds() > 60),
            now,
        },
    )
    .await?;
    associations.apply(&ucreq, entry_id).await?;
    let hold = topic.is_announcement()
        || compute_subscription_hold(pool, &topic, me, false).await.map_err(crate::api::Fallback::after_write)?;
    let root_gcid = topic.is_root_topic().then_some(topic.group_category_id).flatten();
    gw7::create_entry_participants(
        pool,
        topic.id,
        entry_id,
        me,
        topic.root_account_id,
        root_gcid,
        topic.summary_enabled,
        !hold,
        now,
    )
    .await?;
    if let Some((sid, att)) = graded_sub {
        gw7::sync_discussion_submission_attachments(pool, topic.id, me, sid, att.as_deref(), now).await?;
    }
    if let Some(aid) = first_submission {
        submit_first_entry(call, topic.id, topic.context_id, aid, me, now).await.map_err(crate::api::Fallback::after_write)?;
    }
    if let Some(course_id) = module_course.filter(|_| !module_tags.is_empty()) {
        super::module_action::context_module_action(
            &call.ctx,
            course_id,
            me,
            &module_contents,
            super::module_action::ModuleAction::Contributed,
        )
        .await
        .map_err(|_| Fallback::AFTER_WRITE)?;
    }
    if root_entry_id.is_some() && (topic.assignment_id.is_some() || topic.todo_date.is_some()) {
        gw7::touch_topic_participant_users(pool, topic.id, now).await?;
    }
    if let Some(recips) = stream_recipients.filter(|r| !r.is_empty()) {
        // `context.short_name`: a course's `course_code`
        let course_code = match ctx {
            ResolvedContext::Course(c) => canvas_db::discussions_store::course_code(pool, c.id).await.map_err(crate::api::Fallback::after_write)?,
            ResolvedContext::Group(_) => None,
        };
        let short_name = match ctx {
            ResolvedContext::Course(_) => course_code.as_deref().unwrap_or(""),
            ResolvedContext::Group(_) => group.as_ref().and_then(|g| g.name.as_deref()).unwrap_or(""),
        };
        let can_see = if topic.require_initial_post {
            let cid = matches!(ctx, ResolvedContext::Course(_)).then_some(topic.context_id);
            Some(gw7::topic_user_ids_who_have_posted_and_admins(pool, topic.id, cid).await?)
        } else {
            None
        };
        let mut fresh = gdisc::find_topic(pool, topic.id).await?.ok_or(crate::api::Fallback::AFTER_WRITE)?;
        // Rails builds the stream item from the topic it loaded before the entry's
        // `update_topic` (`update_all`): last_reply_at and updated_at from before the write
        fresh.updated_at = topic.updated_at;
        fresh.last_reply_at = topic.last_reply_at;
        if let Some(extra) = gw7::stream_topic_extra(pool, topic.id).await? {
            let (total, latest) = gw7::latest_root_entries_for_stream(pool, topic.id, 3).await?;
            let att = match fresh.attachment_id {
                Some(a) => gw7::topic_attachment_summary(pool, a).await?,
                None => None,
            };
            let yaml = build_topic_stream_item_yaml_ext(
                &fresh,
                &extra,
                total,
                &latest,
                short_name,
                can_see.as_deref(),
                att.as_ref().map(|(id, name)| (*id, name.as_deref())),
                crate::routes::graphql::StreamTimes::Loaded,
            );
            let read_states = gw7::topic_participant_read_states(pool, topic.id, &recips).await?;
            gw7::upsert_discussion_topic_stream_item(
                pool,
                topic.id,
                &topic.context_type,
                topic.context_id,
                &yaml,
                &recips,
                &read_states,
                now,
            )
            .await?;
        }
    }

    // `after_transaction_commit { update_materialized_view }`: after
    // `@entry.save`'s transaction, so a failure here keeps the rows above
    enqueue_create_materialized_view(pool, topic.id, now).await?;
    // `has_a_broadcast_policy`'s `after_transaction_commit`, registered after the
    // materialized view's
    if let Some(b) = broadcast {
        b.send(pool, &crate::notifications::base_url(&call.ctx), entry_id, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    // `log_asset_access(@topic, "topics", "topics", "participate")`
    let (_, _, root_account, membership) = match ctx {
        ResolvedContext::Course(c) => {
            let enr = canvas_db::discussions_store::user_course_enrollment_feed(pool, c.id, me).await?;
            ("Course", c.id, c.root_account_id, enr.map(|(_, t)| t))
        }
        ResolvedContext::Group(g) => {
            let gm = canvas_db::discussions_store::user_group_membership_uuid(pool, g.id, me).await?;
            ("Group", g.id, g.root_account_id, gm.map(|_| "GroupMembership".to_string()))
        }
    };
    let asset = if topic.is_announcement() {
        format!("announcement_{}", topic.id)
    } else {
        format!("discussion_topic_{}", topic.id)
    };
    canvas_db::discussions_store::log_asset_participate(
        pool,
        me,
        ctx_type,
        ctx_id,
        root_account,
        &asset,
        "topics",
        "topics",
        topic.title.as_deref(),
        membership.as_deref(),
        now,
    )
    .await?;

    if let Some(plan) = upload {
        let mut touched = vec![topic.id];
        touched.extend(topic.root_topic_id);
        attach_upload(call, plan, entry_id, &touched, me, now).await?;
    }

    Ok(Ok(entry_id))
}

/// An uploaded `attachment` as `Attachment#uploaded_data=` reads it, checked
/// before any write.
struct UploadPlan {
    file: UploadedFile,
    store: LocalStore,
    filename: String,
    display_name: String,
    content_type: String,
}

fn plan_upload(call: &Call, file: UploadedFile, assignment_id: Option<i64>) -> Result<UploadPlan, Fallback> {
    if assignment_id.is_some() {
        // `create_attachment` files it in the user's submissions folder
        return Err(Fallback("discussion_entry#add_entry attachment on a graded topic"));
    }
    if file.bytes.len() > 1024 {
        return Err(Fallback("discussion_entry#add_entry attachment quota check"));
    }
    let original = file.filename.clone().unwrap_or_default();
    // `Attachment#filename=`: the display name keeps the original name, the
    // filename is `attachment_fu`'s `sanitize_filename`
    let filename = sanitize_upload_filename(&original);
    // `assert_file_extension` appends one when Ruby's `split(".")` (trailing
    // empties dropped) has fewer than two pieces
    let mut pieces: Vec<&str> = filename.split('.').collect();
    while pieces.last() == Some(&"") {
        pieces.pop();
    }
    if pieces.len() < 2 {
        return Err(Fallback("discussion_entry#add_entry attachment filename without extension"));
    }
    let display_name = file_store::truncate_filename(&original, 255);
    // `detect_mimetype`
    let content_type = match file.content_type.as_deref().map(str::trim) {
        Some(ct) if !ct.is_empty() && ct != "application/octet-stream" => ct.to_string(),
        _ => file_store::mimetype(&original).to_string(),
    };
    if content_type == "unknown/unknown" || content_type == "application/x-unknown" || content_type.contains("ERROR") {
        return Err(Fallback("discussion_entry#add_entry attachment content type"));
    }
    // thumbnails (`create_thumbnail_size`) and media objects
    if content_type.starts_with("image") || content_type.starts_with("video") || content_type.starts_with("audio") || content_type == "application/x-flash-video" {
        return Err(Fallback("discussion_entry#add_entry attachment image or media"));
    }
    let store = LocalStore::from_env(call.ctx.app.test_mode)?;
    Ok(UploadPlan { file, store, filename, display_name, content_type })
}

/// `AttachmentFu#sanitize_filename`: strip, drop any path, then every
/// character but ASCII word characters, `.` and `-` becomes `_`.
fn sanitize_upload_filename(name: &str) -> String {
    let name = name.trim();
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or(name);
    leaf.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') { c } else { '_' }).collect()
}

/// `create_attachment` then the second `@entry.save`: a user file in
/// `my files/unfiled` (linked to an existing root with the same md5, else
/// written to the store), renamed past duplicates, set on the entry.
async fn attach_upload(
    call: &Call,
    plan: UploadPlan,
    entry_id: i64,
    topic_ids: &[i64],
    me: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root_account = call.ctx.domain_root_account.id;
    let namespace = format!("account_{root_account}");
    let md5 = file_store::md5_hex(&plan.file.bytes);
    let mut root = None;
    for (id, filename) in du::md5_root_candidates(pool, &md5, &namespace, &plan.content_type).await? {
        if plan.store.exists(id, &filename) {
            root = Some((id, filename));
            break;
        }
    }
    let (folder, _) = du::user_unfiled_folder(pool, me, now).await?;
    let uuid = file_store::generate_uuid();
    let att = fdb::insert_attachment(
        pool,
        &fdb::NewAttachment {
            context_type: "User",
            context_id: me,
            root_account_id: root_account,
            folder_id: Some(folder.id),
            user_id: None,
            filename: root.as_ref().map_or(plan.filename.as_str(), |(_, f)| f.as_str()),
            display_name: &plan.display_name,
            content_type: &plan.content_type,
            uuid: &uuid,
            locked: false,
            file_state: "available",
            workflow_state: "processed",
            category: "uncategorized",
            namespace: Some(&namespace),
            size: Some(plan.file.bytes.len() as i64),
            md5: Some(&md5),
            now,
        },
    )
    .await?;
    match &root {
        Some((root_id, _)) => du::set_root_attachment(pool, att.id, *root_id).await?,
        None => {
            plan.store
                .write(att.id, &plan.filename, &plan.file.bytes)
                .map_err(crate::api::Fallback::after_write)?;
            // `run_after_attachment_saved`
            if plan.content_type.contains("text") {
                let default_shard_id = canvas_db::default_shard_id(pool).await?;
                let job = canvas_jobs::ruby::RubyJob::PerformableMethod(canvas_jobs::ruby::PerformableMethod::on_record(
                    "Attachment",
                    att.id,
                    "infer_encoding",
                )
                // `delay.infer_encoding` from the attachment itself
                .sender(canvas_jobs::ruby::Sender::SelfObject));
                let opts = canvas_jobs::ruby::RubyOptions {
                    shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
                    ..canvas_jobs::ruby::RubyOptions::default()
                };
                let mut conn = pool.acquire().await?;
                canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
    }
    let att = file_store::handle_duplicates(pool, &att, "rename", None, now).await?;
    du::touch_user(pool, me, now).await?;
    du::attach_to_entry(pool, entry_id, att.id, topic_ids, now).await?;
    Ok(())
}

/// `DiscussionTopic#ensure_particular_submission` for a student's first entry:
/// `assignment.submit_homework(user, submission_type: "discussion_topic", submitted_at:
/// <earliest active entry>)`, then the submission save jobs.
async fn submit_first_entry(
    call: &Call,
    topic_id: i64,
    course_id: i64,
    assignment_id: i64,
    user_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let (submitted_at, _) = gw12::user_entry_stats(pool, topic_id, user_id).await?;
    let (due_at, post_manually) = gw12::assignment_due_and_post_manually(pool, assignment_id)
        .await?
        .ok_or(Fallback("discussion_entry#add_entry graded topic"))?;
    let course = gdisc::find_course_meta(pool, course_id)
        .await?
        .ok_or(Fallback("discussion_entry#add_entry graded topic"))?;
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = canvas_flags::Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let acct = canvas_flags::Target::account(&env, course.account_id)
        .await
        .map_err(|_| Fallback("discussion_entry#add_entry flag eval"))?;
    let checkpoints = env.feature_enabled(&acct, "discussion_checkpoints").await.unwrap_or(false);
    let ek = crate::routes::submissions::sub_encryption_key(call)?.to_string();
    let opts = sg::SubmitHomeworkOpts {
        submission_type: Some("discussion_topic"),
        body: None,
        url: None,
        // `ensure_submission` then sets the entries' attachment ids (none on a first
        // entry: the caller falls back otherwise), `""`
        attachment_ids: Some(Vec::new()),
        media_comment_id: None,
        media_comment_type: None,
        submitted_at,
        comment: None,
        group_comment: false,
        eula_agreement_timestamp: None,
        resource_link_lookup_uuid: None,
        annotatable_attachment_id: None,
        effective_due_date: due_at,
        post_manually,
        discussion_checkpoints_enabled: checkpoints,
        encryption_key: &ek,
        request_id: "MISSING",
    };
    let res = crate::routes::modules::module_action::with_module_actions(&call.ctx, sg::submit_homework(pool, assignment_id, user_id, &opts, now))
        .await?
        .map_err(|_| Fallback::after_write(Fallback("discussion_entry#add_entry submit_homework")))?;
    crate::routes::submissions::enqueue_submission_save_jobs(pool, course.id, &res.all_sub_ids, now).await
}

/// `DiscussionEntry` `after_save :update_materialized_view` (as `CreateDiscussionEntry` enqueues it).
async fn enqueue_create_materialized_view(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let default_shard_id = canvas_db::default_shard_id(pool).await?;
    // `ActiveRecord::Base.current_xlog_location`: the primary's WAL position
    let xlog = canvas_db::discussions_store::current_xlog_location(pool).await?;
    let xlog = canvas_jobs::ruby::RubyValue::Str(xlog);
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_record(
            "DiscussionTopic::MaterializedView",
            topic_id,
            "update_materialized_view",
        )
        // `handle_asynchronously`: `delay(sender:).update_materialized_view(synchronous: true,
        // xlog_location: current_xlog_location)`, called from `DiscussionTopic`
        .kwargs(vec![
            ("synchronous".into(), canvas_jobs::ruby::RubyValue::Bool(true)),
            ("xlog_location".into(), xlog),
        ])
        .sender(canvas_jobs::ruby::Sender::Other),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        singleton: Some(format!("materialized_discussion:{topic_id}")),
        shard_id: canvas_jobs::ruby::shard_id_from_default(default_shard_id),
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    let mut conn = pool.acquire().await?;
    canvas_jobs::ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}
