//! `DiscussionTopicsApiController#add_entry` / `#add_reply` writes: `build_entry` +
//! `save_entry` for a plain-message entry, with the `DiscussionEntry` save callbacks
//! (participants, stream item, materialized view job, graded submission attachments)
//! the GraphQL `CreateDiscussionEntry` port runs.

use axum::http::StatusCode;
use chrono::NaiveDateTime;
use canvas_db::discussions_uploads as du;
use canvas_db::files_store as fdb;
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_wave7 as gw7;
use canvas_db::graphql_w12_writes as gw12;
use canvas_db::submissions_grading as sg;
use canvas_policy::coursework_facts::{CourseworkScope, DiscussionEntry as PolicyEntry};
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::UserId;
use canvas_serializers::discussion::EntryArgs;

use super::super::courses::{Outcome, unauthorized};
use super::{DiscPerm, ResolvedContext, context_base_scope};
use crate::api::{Call, Fallback};
use crate::file_store::{self, LocalStore, UploadedFile};
use crate::routes::graphql::compute_subscription_hold;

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
    let raw = call.params.get("message");
    let (entry_id, has_mentions) = match save_entry(call, ctx, topic_id, parent, me, upload, raw).await? {
        Ok(pair) => pair,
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
    let mut out = super::entries::serialize_entries(call, ctx, &[entry_id], eargs)
        .await
        .map_err(Fallback::after_write)?
        .pop()
        .ok_or(Fallback::AFTER_WRITE)?;
    // When mentions are created on a new entry, Mention's StreamItem callback
    // preloads empty `discussion_entry_participants` on `@entry` before
    // `create_participants` writes the author's `"read"` row, so Rails'
    // in-memory `read_state` returns `"unread"` in the 201 response.
    if has_mentions {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("read_state".into(), serde_json::Value::String("unread".into()));
        }
    }
    Ok(call.enc.render(StatusCode::CREATED, out))
}

/// The authorization and every write of a new entry with the raw `message`
/// HTML: `(entry_id, has_mentions)`, or the response that refused or rejected it.
pub(crate) async fn save_entry(
    call: &Call,
    ctx: &ResolvedContext,
    topic_id: i64,
    parent: Option<Parent>,
    me: i64,
    upload: Option<UploadedFile>,
    raw: Option<&str>,
) -> Result<Result<(i64, bool), axum::response::Response>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    // stream items serialize times in the request's `Time.zone`
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let Some(topic) = gdisc::find_topic(pool, topic_id).await? else {
        return Err(Fallback::NOT_FOUND);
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
            let stud = super::module_action::context_course_id(ctx)
                .and_then(|cid| p.facts.courses.get(&canvas_policy::ids::CourseId(cid)))
                .is_some_and(|course| p.grants(course, Some(UserId(me)), "participate_as_student"));
            (p.grants(&draft, Some(UserId(me)), "create"), stud, p.grants(&draft, Some(UserId(me)), "attach"))
        })
        .await?;
    if !can_create {
        return Ok(Err(unauthorized(call)));
    }

    // An ungraded entry checks the user's existing usage, not the
    // incoming file size. Rails skips the check for files of at most 1 KiB.
    let invalid_upload = if call.ctx.api {
        use crate::api::Param;
        match call.params.value("attachment") {
            None | Some(Param::Null | Param::Bool(false)) => None,
            Some(v @ (Param::Bool(true) | Param::Num(_))) => return Err(Fallback::no_method_on("empty?", v)),
            Some(v) if !can_attach || v.blank() => None,
            Some(v @ Param::Hash(_)) if assignment_id.is_none() => return Err(Fallback::no_method_on("size", v)),
            Some(v) => Some(v),
        }
    } else {
        super::entries::entry_upload(call)?
    };
    let upload = match upload.filter(|f| !f.bytes.is_empty() && can_attach) {
        Some(f) => {
            if assignment_id.is_none() && f.bytes.len() > 1024 {
                let site_admin = crate::site_admin::id(&call.ctx).await?;
                let (quota, used) = fdb::get_quota(pool, "User", me, Some(site_admin)).await?;
                if used > quota {
                    return Ok(Err(call.enc.render(
                        StatusCode::BAD_REQUEST,
                        serde_json::json!({ "errors": { "base": "User storage quota exceeded" } }),
                    )));
                }
            }
            Some(plan_upload(call, f)?)
        }
        None => None,
    };

    // The model sets depth before validation. Only after validation does
    // infer_root_entry_id drop the parent (flat) or collapse it to its root.
    let mut parent_id = parent.map(|p| p.id);
    let parent = match parent_id {
        Some(id) => gdisc::find_entry(pool, id).await?,
        None => None,
    };
    let depth = parent.as_ref().and_then(|p| p.depth).unwrap_or(0).saturating_add(1);
    let disc_type = topic.discussion_type.as_deref().unwrap_or("not_threaded");
    if disc_type == "flat" {
        parent_id = None;
    } else if parent_id.is_some() && disc_type != "threaded"
        && !canvas_db::discussions_store::topic_has_threaded_replies(pool, topic.id).await?
    {
        parent_id = parent.as_ref().map(|p| p.root_entry_id.unwrap_or(p.id));
    }
    let root_entry_id = parent_id.and_then(|_| parent.as_ref().map(|p| p.root_entry_id.unwrap_or(p.id)));

    // `process_incoming_html_content`, then `DiscussionEntry`'s sanitize on save, which
    // strips `id` attributes (except `a.instructure_inline_media_comment`);
    // `parse_and_create_mentions` scans `[data-mention]`.
    let (message, message_too_long) =
        super::topics::sanitize_entry_message_html(
            call, raw.unwrap_or_default(), !call.ctx.api && super::entries::plaintext_entry(call),
        ).await?;
    // the model's validations fail the save: `render json: @entry.errors`
    let mut model_errors = serde_json::Map::new();
    if message_too_long {
        model_errors.insert("message".into(), super::topics::message_too_long_error(super::topics::ENTRY_MESSAGE_MAX_CHARS));
    }
    if depth > 50 {
        model_errors.insert(
            "base".into(),
            serde_json::json!([{
                "attribute": null,
                "message": "Maximum entry depth reached",
                "type": "Maximum entry depth reached",
            }]),
        );
    }
    if parent.as_ref().is_some_and(|p| p.discussion_topic_id != Some(topic.id)) {
        let msg = "Parent entry must belong to the same discussion topic";
        model_errors.insert("parent_id".into(), serde_json::json!([{
            "attribute": "parent_id", "message": msg, "type": msg
        }]));
    }
    if !model_errors.is_empty() {
        return Ok(Err(call.enc.render(
            axum::http::StatusCode::BAD_REQUEST,
            serde_json::json!({ "errors": model_errors }),
        )));
    }
    let candidate_mention_ids = extract_data_mention_ids(&message)?;
    let mentioned_user_ids = if candidate_mention_ids.is_empty() {
        Vec::new()
    } else {
        gw7::existing_user_ids(pool, &candidate_mention_ids).await?
    };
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

    let module_course = super::module_action::context_course_id(ctx);
    let mut submission_topic = topic.id;
    let mut graded_subs = Vec::new();
    let mut pending = Vec::new();
    let mut checkpoints = false;
    if let Some(aid) = assignment_id {
        crate::routes::lti::asset_processor_entry_precheck(&call.ctx, topic.assignment_id, topic.root_account_id, Some(me)).await?;
        // A child contributes to the course assignment, using just the student's group entries.
        if is_student
            && let Some(cid) = module_course
            && let Some(asgn) = gw7::find_graded_topic_assignment(pool, aid).await?
            && asgn.workflow_state != "deleted"
        {
            let differentiated = asgn.only_visible_to_overrides
                || gw7::has_active_overrides_for_assignment(pool, aid).await?;
            if !differentiated || canvas_db::modules_rows::visible_assignment_ids_for_students(pool, cid, &[me])
                .await?.contains(&aid)
            {
                if topic.is_root_topic() {
                    submission_topic = gw7::child_topic_for_user(pool, topic.id, me).await?.unwrap_or(topic.id);
                }
                let account = perm.facts.courses[&canvas_policy::ids::CourseId(cid)].account.0;
                checkpoints = super::entries::checkpoints_enabled(call, account).await?;
                if asgn.has_sub_assignments && checkpoints {
                    let mut submits = Vec::new();
                    let mut existing = Vec::new();
                    plan_checkpoint_submissions(
                        pool, me, &topic, submission_topic, cid, aid, root_entry_id.is_none(), now,
                        &mut submits, &mut existing,
                    ).await?;
                    graded_subs.extend(existing.into_iter().map(|(id, _)| id));
                    pending.extend(submits.into_iter().map(|(id, at, due)| (cid, id, Some(at), due)));
                } else {
                    match gw7::find_active_submission_for_user(pool, aid, me).await? {
                        Some((sid, Some(st), ws, _)) if st == "discussion_topic" && ws != "unsubmitted" => {
                            graded_subs.push(sid);
                        }
                        _ => {
                            let due = if differentiated {
                                gw7::submission_cached_due_date(pool, aid, me).await?.flatten()
                            } else {
                                None
                            };
                            pending.push((cid, aid, None, due));
                        }
                    }
                }
            }
        }
    }
    if !pending.is_empty() {
        crate::routes::submissions::sub_encryption_key(call)?;
    }
    // `context_module_action_later` (inline outside production):
    // `topic.context_module_action(user, :contributed)` on the topic's and its
    // assignment's module items, after the entry's submit; a child topic acts for its root
    let (module_topic, module_assignment) = match topic.root_topic_id {
        Some(rt) => match gdisc::find_topic(pool, rt).await? {
            Some(root) => (root.id, root.assignment_id),
            None => (topic.id, topic.assignment_id),
        },
        None => (topic.id, topic.assignment_id),
    };
    let mut module_contents = vec![("DiscussionTopic", module_topic)];
    module_contents.extend(module_assignment.map(|a| ("Assignment", a)));
    let module_tags = canvas_db::discussions_store::context_module_tags_for_contents(pool, &module_contents).await?;
    // Pre-check outgoing `api_user_content` rewrite before any write so response serialization never falls back.
    super::topics::resolve_disc_api_user_content(call, ctx, me, Some(&message), "discussion_entry_0").await?;
    let entry_facts = crate::notifications::EntryFacts {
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
    };
    let mention_broadcast = if mentioned_user_ids.is_empty() {
        None
    } else {
        let readable = mention_readers(call, ctx, (topic.id, topic.root_topic_id), assignment_id, me, &mentioned_user_ids).await?;
        crate::notifications::plan_mentions(
            pool,
            &crate::notifications::MentionFacts { entry: &entry_facts, mentioned: &mentioned_user_ids, readable: &readable },
        )
        .await?
    };
    let broadcast = crate::notifications::plan_entry_mentioning(pool, &entry_facts, &mentioned_user_ids).await?;
    let stream_recipients = if root_entry_id.is_none() {
        Some(super::topic_stream::entry_recipients(pool, ctx, &topic, me, now).await?)
    } else {
        None
    };
    let entry_id = gw7::insert_discussion_entry(
        pool,
        &gw7::CreateEntryInput {
            topic_id: topic.id,
            root_topic_id: topic.root_topic_id,
            user_id: me,
            root_account_id: topic.root_account_id,
            message: raw.map(|_| message.as_str()),
            parent_id,
            root_entry_id,
            depth,
            attachment_id: None,
            quoted_entry_id: None,
            is_anonymous_author: false,
            update_last_reply_at: topic.last_reply_at.is_none_or(|lr| (now - lr).num_seconds() > 60),
            now,
        },
    )
    .await
    .map_err(|e| {
        // insert_discussion_entry rolled back its transaction. The normal
        // controller rescue runs before respond_to sets the JSON format.
        if !call.ctx.api {
            use crate::page::error_pages::ErrorAt;
            crate::after_write::note_error_at(ErrorAt {
                before_format: true,
                ..ErrorAt::new(ctx.context_type(), ctx.id(), None)
            });
        }
        let error = crate::api::raised::db_err(e);
        if error.0 == Fallback::AFTER_WRITE.0 {
            // write-safety: the failed INSERT rolled back. Render the error locally.
            Fallback::RAISED
        } else {
            error
        }
    })?;
    associations.apply(&ucreq, entry_id).await?;
    if !mentioned_user_ids.is_empty() {
        gw7::insert_mentions(pool, entry_id, &mentioned_user_ids, topic.root_account_id, now).await?;
    }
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
    // DiscussionEntry registers its materialized view callback before
    // ensure_submission registers Submission's after-save jobs.
    enqueue_create_materialized_view(pool, topic.id, now).await?;
    for (course, aid, at, due) in pending {
        let sid = submit_first_entry(call, submission_topic, course, aid, me, at, due, checkpoints, now)
            .await.map_err(Fallback::after_write)?;
        graded_subs.push(sid);
    }
    for &sid in &graded_subs {
        sync_entry_attachments(pool, submission_topic, me, sid, topic.root_account_id, now).await?;
    }
    // `send_lti_asset_processor_notification` on the entry's save
    let ap_save = || crate::routes::lti::AssetProcessorEntrySave {
        entry: entry_id, user: Some(me), assignment: topic.assignment_id, root_account: topic.root_account_id,
        deleted: false, current_user: Some(me),
    };
    crate::routes::lti::notify_asset_processors_of_entry_ctx(&call.ctx, ap_save()).await.map_err(crate::routes::lti::after_notify)?;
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
    if !mentioned_user_ids.is_empty() || stream_recipients.as_ref().is_some_and(|r| !r.is_empty()) {
        // `context.short_name`: a course's `course_code`
        let course_code = match ctx {
            ResolvedContext::Course(c) => canvas_db::discussions_store::course_code(pool, c.id).await.map_err(crate::api::Fallback::after_write)?,
            ResolvedContext::Group(_) => None,
        };
        let short_name = match ctx {
            ResolvedContext::Course(_) => course_code.as_deref().unwrap_or(""),
            ResolvedContext::Group(g) => g.name.as_deref().unwrap_or(""),
        };
        let can_see = if topic.require_initial_post {
            let cid = matches!(ctx, ResolvedContext::Course(_)).then_some(topic.context_id);
            Some(gw7::topic_user_ids_who_have_posted_and_admins(pool, topic.id, cid).await?)
        } else {
            None
        };
        // Rails runs `after_create :queue_create_stream_items` (topic stream item)
        // before `after_save :parse_and_create_mentions` (entry stream item).
        if let Some(recips) = stream_recipients.filter(|r| !r.is_empty()) {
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
                let yaml = build_topic_stream_item_yaml_ruby(
                    &zone,
                    &fresh,
                    &extra,
                    total,
                    &latest,
                    short_name,
                    can_see.as_deref(),
                    att.as_ref().map(|(id, name)| (*id, name.as_deref())),
                );
                let read_states = gw7::topic_participant_read_states(pool, topic.id, &recips).await?;
                canvas_db::discussions_store::upsert_stream_item_preserving_seq(
                    pool,
                    "DiscussionTopic",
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
        // The mentions' stream items, then their broadcasts, one per `Mention`.
        if !mentioned_user_ids.is_empty() {
            upsert_mention_stream_item(
                pool,
                &zone,
                entry_id,
                topic.title.as_deref(),
                &topic.context_type,
                topic.context_id,
                can_see.as_deref(),
                short_name,
                &mentioned_user_ids,
                // mentions save before the author's entry participant: unread
                None,
                EntrySave::Create,
                now,
            )
            .await?;
            if let Some(b) = mention_broadcast {
                let mentions = gw7::entry_mention_users(pool, entry_id).await.map_err(Fallback::after_write)?;
                b.send(pool, &crate::notifications::base_url(&call.ctx), entry_id, &mentions, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
    }

    if let Some(b) = broadcast {
        b.send(pool, &crate::notifications::base_url(&call.ctx), entry_id, now)
            .await
            .map_err(Fallback::after_write)?;
    }

    if let Some(value) = invalid_upload {
        // A failed request never reaches the page-view callback that
        // flushes the participation log, but the entry has been saved.
        if assignment_id.is_some() {
            submissions_folder(pool, ctx, me, now).await.map_err(Fallback::after_write)?;
        }
        return Err(upload_error(call, value));
    }

    // `log_asset_access(@topic, "topics", "topics", "participate")`
    super::log_topic_participate(pool, ctx, me, topic.id, topic.title.as_deref(), now).await?;

    if let Some(plan) = upload {
        let mut touched = vec![topic.id];
        touched.extend(topic.root_topic_id);
        attach_upload(call, plan, entry_id, &touched, me, assignment_id.and(Some(ctx)), now)
            .await.map_err(Fallback::after_write)?;
        // The second entry save sees the file the first one could not.
        for &sid in &graded_subs {
            sync_entry_attachments(pool, submission_topic, me, sid, topic.root_account_id, now).await?;
        }
        crate::routes::lti::notify_asset_processors_of_entry_ctx(&call.ctx, ap_save()).await.map_err(crate::routes::lti::after_notify)?;
    }

    Ok(Ok((entry_id, !mentioned_user_ids.is_empty())))
}

/// Attachment#uploaded_data= calls rewind after the controller saves
/// the entry. Unlike the topic controller, there is no outer transaction.
pub(super) fn upload_error(call: &Call, value: &crate::api::Param) -> Fallback {
    if !call.ctx.api {
        crate::after_write::note_committed_page(&call.ctx);
    }
    Fallback::after_write(crate::after_write::RubyError {
        class: "NoMethodError",
        message: format!("undefined method 'rewind' for {}", crate::api::raised::receiver(value)),
    })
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

fn plan_upload(call: &Call, file: UploadedFile) -> Result<UploadPlan, Fallback> {
    let original = file.filename.clone().unwrap_or_default();
    // `Attachment#filename=`: the display name keeps the original name, the
    // filename is `attachment_fu`'s `sanitize_filename`
    let mut filename = sanitize_upload_filename(&original);
    let display_name = file_store::truncate_filename(&original, 255);
    let mut content_type = match file.content_type.as_deref().map(str::trim) {
        Some(ct) if !ct.is_empty()
            && !matches!(ct, "application/octet-stream" | "application/x-unknown" | "unknown/unknown")
            && !ct.contains("ERROR") => ct.to_owned(),
        _ => file_store::mimetype(&original).to_owned(),
    };
    // Attachment#assert_file_extension and #extension. A trailing dot
    // counts as an unknown extension and is left as is.
    if !filename.contains('.') {
        if content_type.contains("zip") {
            content_type = "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into();
            filename.push_str(".docx");
        } else if let Some(ext) = file_store::extension_for_mime(&content_type) {
            filename.push('.');
            filename.push_str(ext);
        }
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

async fn submissions_folder(
    pool: &canvas_db::PgPool,
    ctx: &ResolvedContext,
    me: i64,
    now: chrono::NaiveDateTime,
) -> Result<i64, Fallback> {
    let name = match ctx {
        ResolvedContext::Course(c) => canvas_db::submissions_rows::course_name(pool, c.id).await?,
        ResolvedContext::Group(g) => g.name.clone(),
    };
    Ok(sg::get_or_create_submissions_folder(pool, "User", me, 0, ctx.id(), name.as_deref().unwrap_or_default(), now).await?)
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
    submission_context: Option<&ResolvedContext>,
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
    let folder_id = match submission_context {
        Some(ctx) => submissions_folder(pool, ctx, me, now).await?,
        None => du::user_unfiled_folder(pool, me, now).await?.0.id,
    };
    let uuid = file_store::generate_uuid();
    let mut att = fdb::insert_attachment(
        pool,
        &fdb::NewAttachment {
            context_type: "User",
            context_id: me,
            root_account_id: root_account,
            folder_id: Some(folder_id),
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
            crate::routes::files::thumbnail::create(&call.ctx, &plan.store, &att, now).await?;
            if plan.content_type.contains("text") {
                let shard = canvas_db::default_shard_id(pool).await?;
                let mut conn = pool.acquire().await?;
                file_store::enqueue_infer_encoding(&mut conn, att.id, shard, now).await?;
            }
        }
    }
    if plan.content_type.starts_with("video") || plan.content_type.starts_with("audio")
        || plan.content_type == "application/x-flash-video"
    {
        du::mark_previewable_media(pool, att.id).await?;
        att.media_entry_id = Some("maybe".into());
        crate::routes::files::ensure_media_object(&call.ctx, &att).await?;
    }
    let att = file_store::handle_duplicates(pool, &att, "rename", None, now).await?;
    du::touch_user(pool, me, now).await?;
    du::attach_to_entry(pool, entry_id, att.id, topic_ids, now).await?;
    Ok(())
}

/// `ensure_submission` updates the current submission version in place
/// when the sorted entry attachment ids change.
pub(super) async fn sync_entry_attachments(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    user_id: i64,
    sid: i64,
    root_account_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let sub = sg::load_submission_by_id(pool, sid).await?.ok_or(Fallback::AFTER_WRITE)?;
    let ids = gw7::user_entry_attachment_ids(pool, topic_id, user_id).await?;
    let csv = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    if sub.attachment_ids.as_deref() == Some(csv.as_str()) {
        return Ok(());
    }
    gw7::sync_discussion_submission_attachments(pool, topic_id, user_id, sid, sub.attachment_ids.as_deref(), now).await?;
    gw7::ensure_submission_attachment_associations(pool, sid, root_account_id, &ids, now).await?;
    refresh_submission_version(pool, sid, &["attachment_ids"]).await
}

pub(super) async fn refresh_submission_version(
    pool: &canvas_db::PgPool,
    sid: i64,
    leading: &[&str],
) -> Result<(), Fallback> {
    if let Some((id, _)) = canvas_db::modules_rows::latest_version(pool, "Submission", sid).await? {
        let sub = sg::load_submission_by_id(pool, sid).await?.ok_or(Fallback::AFTER_WRITE)?;
        canvas_db::modules_rows::set_version_yaml(pool, id, &sub.to_loaded_version_yaml(leading)).await?;
    }
    Ok(())
}

/// `ensure_submission`'s checkpoint branch, before the entry is written: which
/// checkpoints this entry makes due (`reply_to_topic` on a first top-level
/// entry, `reply_to_entry` once there are enough replies), split into new
/// submissions and existing ones.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn plan_checkpoint_submissions(
    pool: &canvas_db::PgPool,
    user_id: i64,
    topic: &gdisc::DiscussionTopicFullRow,
    submission_topic_id: i64,
    course_id: i64,
    parent_id: i64,
    top_level: bool,
    now: NaiveDateTime,
    submits: &mut Vec<(i64, NaiveDateTime, Option<NaiveDateTime>)>,
    existing: &mut Vec<(i64, Option<String>)>,
) -> Result<(), Fallback> {
    use crate::api::raised::db_err;
    let (top_min, replies, reply_min) =
        gw7::user_entry_checkpoint_stats(pool, submission_topic_id, user_id)
            .await
            .map_err(db_err)?;
    // this entry, created at `now`, joins the counts when writing to submission_topic_id
    let (top_min, replies, reply_min) = if submission_topic_id != topic.id {
        (top_min, replies, reply_min)
    } else if top_level {
        (top_min.or(Some(now)), replies, reply_min)
    } else {
        (top_min, replies + 1, reply_min.or(Some(now)))
    };
    for cp in gw12::ordered_checkpoints(pool, parent_id).await.map_err(db_err)? {
        let at = match cp.sub_assignment_tag.as_deref() {
            Some("reply_to_topic") => top_min,
            Some("reply_to_entry") => {
                (replies > 0 && replies >= i64::from(topic.reply_to_entry_required_count))
                    .then_some(reply_min)
                    .flatten()
            }
            _ => continue,
        };
        let Some(at) = at else { continue };
        let cp_diff = cp.only_visible_to_overrides
            || gw7::has_active_overrides_for_assignment(pool, cp.id)
                .await
                .map_err(db_err)?;
        if cp_diff
            && !canvas_db::modules_rows::visible_assignment_ids_for_students(pool, course_id, &[user_id])
                .await
                .map_err(db_err)?
                .contains(&cp.id)
        {
            continue;
        }
        match gw7::find_active_submission_for_user(pool, cp.id, user_id).await.map_err(db_err)? {
            Some((sub_id, Some(st), ws, att_ids)) if st == "discussion_topic" && ws != "unsubmitted" => {
                existing.push((sub_id, att_ids));
            }
            _ => {
                let eff_due = if cp_diff {
                    gw7::submission_cached_due_date(pool, cp.id, user_id)
                        .await
                        .map_err(db_err)?
                        .flatten()
                } else {
                    None
                };
                submits.push((cp.id, at, eff_due));
            }
        }
    }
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
    submitted_at: Option<NaiveDateTime>,
    override_due: Option<NaiveDateTime>,
    checkpoints: bool,
    now: chrono::NaiveDateTime,
) -> Result<i64, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let submitted_at = match submitted_at {
        Some(at) => Some(at),
        None => gw12::user_entry_stats(pool, topic_id, user_id).await?.0,
    };
    let (due_at, post_manually) = gw12::assignment_due_and_post_manually(pool, assignment_id)
        .await?
        .ok_or(Fallback::AFTER_WRITE)?;
    let ek = crate::routes::submissions::sub_encryption_key(call)?.to_string();
    let opts = sg::SubmitHomeworkOpts {
        submission_type: Some("discussion_topic"),
        body: None,
        url: None,
        attachment_ids: Some(gw7::user_entry_attachment_ids(pool, topic_id, user_id).await?),
        media_comment_id: None,
        media_comment_type: None,
        submitted_at,
        comment: None,
        group_comment: false,
        eula_agreement_timestamp: None,
        resource_link_lookup_uuid: None,
        annotatable_attachment_id: None,
        effective_due_date: override_due.or(due_at),
        post_manually,
        discussion_checkpoints_enabled: checkpoints,
        encryption_key: &ek,
        request_id: "MISSING",
    };
    let res = crate::routes::modules::module_action::with_module_actions(&call.ctx, sg::submit_homework(pool, assignment_id, user_id, &opts, now))
        .await?
        .map_err(Fallback::after_write)?;
    crate::routes::lti::notify_asset_processors_ctx(&call.ctx, assignment_id, res.primary_sub_id).await.map_err(crate::routes::lti::after_notify)?;
    // ensure_particular_submission saves the attachment list after
    // submit_homework. The second save also schedules the singleton jobs.
    crate::routes::submissions::enqueue_submission_save_jobs(pool, course_id, &res.all_sub_ids, now).await?;
    Ok(res.primary_sub_id)
}

/// `DiscussionEntry` `after_save :update_materialized_view` (as `CreateDiscussionEntry` enqueues it).
pub(crate) async fn enqueue_create_materialized_view(
    pool: &canvas_db::PgPool,
    topic_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    // MaterializedView.for creates the row before scheduling the job.
    if canvas_db::discussions_store::find_materialized_view(pool, topic_id)
        .await
        .map_err(Fallback::after_write)?
        .is_none() {
        canvas_db::discussions_store::create_materialized_view_row(pool, topic_id, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    super::entries::enqueue_materialized_view_update(pool, topic_id, canvas_jobs::ruby::Sender::Other, now)
        .await
        .map_err(Fallback::after_write)
}

/// `discussion_entry.grants_right?(user, :read)` for each mentioned user, on
/// the entry before it is saved (`Mention#message`).
/// The mentioned users `entry.grants_right?(user, :read)` for an entry
/// by `author` in `topic_id` (the entry need not be saved yet).
pub(super) async fn mention_readers(
    call: &Call,
    ctx: &ResolvedContext,
    (topic_id, root_topic_id): (i64, Option<i64>),
    assignment_id: Option<i64>,
    author: i64,
    users: &[i64],
) -> Result<std::collections::HashSet<i64>, Fallback> {
    let mut scope = context_base_scope(ctx, Some(author));
    scope.users.extend(users.iter().copied().map(UserId));
    let mut topics = vec![topic_id];
    topics.extend(root_topic_id);
    let cw = CourseworkScope {
        discussion_topics: topics,
        assignments: assignment_id.into_iter().collect(),
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(call, &scope, &cw, &FilesScope::default()).await?;
    perm.ask(|p| {
        let draft = PolicyEntry {
            id: 0,
            discussion_topic_id: topic_id,
            user_id: Some(UserId(author)),
            workflow_state: "active".into(),
        };
        users.iter().copied().filter(|&u| p.grants(&draft, Some(UserId(u)), "read")).collect()
    })
    .await
}

/// `Nokogiri::HTML.fragment(message).search("[data-mention]").pluck("data-mention")`,
/// cast as `User.where(id:)` (`ActiveModel::Type::Integer`).
pub(super) fn extract_data_mention_ids(sanitized_html: &str) -> Result<Vec<i64>, Fallback> {
    if !sanitized_html.contains("data-mention") {
        return Ok(Vec::new());
    }
    let values = canvas_a11y::user_content::attribute_values(sanitized_html, "data-mention")
        .map_err(crate::user_content::gumbo_limit)?;
    let mut ids = Vec::new();
    for v in values {
        if let Some(uid) = crate::api::find::where_id(&v) {
            if !ids.contains(&uid) {
                ids.push(uid);
            }
        }
    }
    Ok(ids)
}

/// Which save serializes the entry into its `StreamItem`; the attribute order
/// follows what that save wrote.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum EntrySave {
    Create,
    /// The API update, which writes `discussion_topic_id` first.
    ApiUpdate,
    /// `DiscussionEntriesController#update`, which leaves it in place.
    WebUpdate,
}

/// `Mention`'s `on_create_send_to_streams { user }`: creates/updates the
/// `DiscussionEntry` `StreamItem` and its `StreamItemInstance` rows.
#[allow(clippy::too_many_arguments)]
pub(super) async fn upsert_mention_stream_item(
    pool: &canvas_db::PgPool,
    zone: &CalTz,
    entry_id: i64,
    topic_title: Option<&str>,
    context_type: &str,
    context_id: i64,
    user_ids_can_see: Option<&[i64]>,
    context_short_name: &str,
    mentioned_user_ids: &[i64],
    read_user_id: Option<i64>,
    save: EntrySave,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let Some(se) = gw7::stream_entry_by_id(pool, entry_id).await? else {
        return Ok(());
    };
    let entry_yaml = build_entry_stream_item_yaml(zone, &se, topic_title, user_ids_can_see, context_short_name, save);
    let mut read_states = std::collections::HashMap::new();
    if let Some(uid) = read_user_id {
        read_states.insert(uid, "read".to_string());
    }
    // one `generate_all` per `Mention`, in creation order
    for &user in mentioned_user_ids {
        gw7::upsert_discussion_entry_stream_item(
            pool,
            entry_id,
            context_type,
            context_id,
            &entry_yaml,
            &[user],
            &read_states,
            now,
        )
        .await?;
    }
    Ok(())
}

use canvas_core::yaml::RubyValue as R;

fn rs(s: &str) -> R {
    R::Str(s.to_string())
}

fn ropt_str(v: Option<&str>) -> R {
    v.map_or(R::Nil, |s| R::Str(s.to_string()))
}

fn ropt_i64(v: Option<i64>) -> R {
    v.map_or(R::Nil, R::Int)
}

fn ropt_i32(v: Option<i32>) -> R {
    v.map_or(R::Nil, |n| R::Int(i64::from(n)))
}

use crate::routes::calendar::tz::CalTz;

/// `ActiveSupport::TimeWithZone`s in the request's `Time.zone`.
struct TwzBuilder<'a> {
    zone: &'a CalTz,
    anchors: u32,
    zone_anchor: Option<u32>,
    shared_utc_anchor: Option<u32>,
}

impl<'a> TwzBuilder<'a> {
    fn new(zone: &'a CalTz) -> Self {
        Self { zone, anchors: 0, zone_anchor: None, shared_utc_anchor: None }
    }

    fn local(&self, dt: chrono::NaiveDateTime) -> R {
        R::Time(canvas_jobs::ruby::naive_utc_to_yaml_time(self.zone.utc_to_local(dt)))
    }

    fn utc_zone(&mut self) -> R {
        if let Some(a) = self.zone_anchor {
            R::Alias(a)
        } else {
            self.anchors += 1;
            let a = self.anchors;
            self.zone_anchor = Some(a);
            R::Anchor(
                a,
                Box::new(R::Object {
                    class: "ActiveSupport::TimeZone".into(),
                    ivars: vec![(rs("name"), rs(&self.zone.iana))],
                }),
            )
        }
    }

    fn time(&mut self, dt: Option<chrono::NaiveDateTime>) -> R {
        let Some(dt) = dt else {
            return R::Nil;
        };
        let yt = canvas_jobs::ruby::naive_utc_to_yaml_time(dt);
        let zone = self.utc_zone();
        R::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (rs("utc"), R::Time(yt)),
                (rs("zone"), zone),
                (rs("time"), self.local(dt)),
            ],
        }
    }

    fn time_shared_first(&mut self, dt: chrono::NaiveDateTime) -> R {
        let yt = canvas_jobs::ruby::naive_utc_to_yaml_time(dt);
        self.anchors += 1;
        let utc_a = self.anchors;
        self.shared_utc_anchor = Some(utc_a);
        let zone = self.utc_zone();
        R::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (rs("utc"), R::Anchor(utc_a, Box::new(R::Time(yt)))),
                (rs("zone"), zone),
                (rs("time"), self.local(dt)),
            ],
        }
    }

    fn time_shared_alias(&mut self, dt: chrono::NaiveDateTime) -> R {
        let yt = canvas_jobs::ruby::naive_utc_to_yaml_time(dt);
        let utc = match self.shared_utc_anchor {
            Some(a) => R::Alias(a),
            None => R::Time(yt),
        };
        let zone = self.utc_zone();
        R::Object {
            class: "ActiveSupport::TimeWithZone".into(),
            ivars: vec![
                (rs("utc"), utc),
                (rs("zone"), zone),
                (rs("time"), self.local(dt)),
            ],
        }
    }
}

fn build_entry_stream_item_yaml(
    zone: &CalTz,
    entry: &gw7::StreamEntryRow,
    topic_title: Option<&str>,
    user_ids_can_see: Option<&[i64]>,
    context_short_name: &str,
    save: EntrySave,
) -> String {
    let mut tz = TwzBuilder::new(zone);
    let msg = entry.message.as_deref().map(truncate_4k_bytes);
    let mut pairs: Vec<(R, R)> = Vec::with_capacity(32);
    if save != EntrySave::Create {
        if save == EntrySave::ApiUpdate {
            pairs.push((rs("discussion_topic_id"), ropt_i64(entry.discussion_topic_id)));
        }
        pairs.push((rs("attachment_id"), ropt_i64(entry.attachment_id)));
        pairs.push((rs("editor_id"), ropt_i64(entry.editor_id)));
        pairs.push((rs("message"), ropt_str(msg)));
        pairs.push((rs("workflow_state"), ropt_str(entry.workflow_state.as_deref())));
        pairs.push((rs("lti_id"), ropt_str(entry.lti_id.as_deref())));
        pairs.push((rs("edited_at"), tz.time(entry.edited_at)));
        pairs.push((rs("id"), R::Int(entry.id)));
        if save == EntrySave::WebUpdate {
            pairs.push((rs("discussion_topic_id"), ropt_i64(entry.discussion_topic_id)));
        }
        pairs.push((rs("user_id"), ropt_i64(entry.user_id)));
        pairs.push((rs("parent_id"), ropt_i64(entry.parent_id)));
        pairs.push((rs("created_at"), tz.time(Some(entry.created_at))));
        pairs.push((rs("updated_at"), tz.time(Some(entry.updated_at))));
        pairs.push((rs("deleted_at"), tz.time(entry.deleted_at)));
        pairs.push((rs("migration_id"), ropt_str(entry.migration_id.as_deref())));
        pairs.push((rs("root_entry_id"), ropt_i64(entry.root_entry_id)));
        pairs.push((rs("depth"), ropt_i32(entry.depth)));
        pairs.push((rs("rating_count"), ropt_i32(entry.rating_count)));
        pairs.push((rs("rating_sum"), ropt_i32(entry.rating_sum)));
        pairs.push((rs("root_account_id"), R::Int(entry.root_account_id)));
        pairs.push((rs("legacy"), R::Bool(entry.legacy)));
        pairs.push((rs("include_reply_preview"), R::Bool(entry.include_reply_preview)));
        pairs.push((rs("is_anonymous_author"), R::Bool(entry.is_anonymous_author)));
        pairs.push((rs("quoted_entry_id"), ropt_i64(entry.quoted_entry_id)));
        pairs.push((rs("pin_type"), ropt_str(entry.pin_type.as_deref())));
        pairs.push((rs("pinned_by_id"), ropt_i64(entry.pinned_by_id)));
    } else {
        pairs.push((rs("id"), R::Int(entry.id)));
        pairs.push((rs("message"), ropt_str(msg)));
        pairs.push((rs("discussion_topic_id"), ropt_i64(entry.discussion_topic_id)));
        pairs.push((rs("user_id"), ropt_i64(entry.user_id)));
        pairs.push((rs("parent_id"), ropt_i64(entry.parent_id)));
        let same_stamp = entry.created_at == entry.updated_at;
        let created_v = if same_stamp {
            tz.time_shared_first(entry.created_at)
        } else {
            tz.time(Some(entry.created_at))
        };
        let updated_v = if same_stamp {
            tz.time_shared_alias(entry.updated_at)
        } else {
            tz.time(Some(entry.updated_at))
        };
        pairs.push((rs("created_at"), created_v));
        pairs.push((rs("updated_at"), updated_v));
        pairs.push((rs("attachment_id"), ropt_i64(entry.attachment_id)));
        pairs.push((rs("workflow_state"), ropt_str(entry.workflow_state.as_deref())));
        pairs.push((rs("deleted_at"), tz.time(entry.deleted_at)));
        pairs.push((rs("migration_id"), ropt_str(entry.migration_id.as_deref())));
        pairs.push((rs("editor_id"), ropt_i64(entry.editor_id)));
        pairs.push((rs("root_entry_id"), ropt_i64(entry.root_entry_id)));
        pairs.push((rs("depth"), ropt_i32(entry.depth)));
        pairs.push((rs("rating_count"), ropt_i32(entry.rating_count)));
        pairs.push((rs("rating_sum"), ropt_i32(entry.rating_sum)));
        pairs.push((rs("root_account_id"), R::Int(entry.root_account_id)));
        pairs.push((rs("legacy"), R::Bool(entry.legacy)));
        pairs.push((rs("include_reply_preview"), R::Bool(entry.include_reply_preview)));
        pairs.push((rs("is_anonymous_author"), R::Bool(entry.is_anonymous_author)));
        pairs.push((rs("quoted_entry_id"), ropt_i64(entry.quoted_entry_id)));
        pairs.push((rs("edited_at"), tz.time(entry.edited_at)));
        pairs.push((rs("pin_type"), ropt_str(entry.pin_type.as_deref())));
        pairs.push((rs("pinned_by_id"), ropt_i64(entry.pinned_by_id)));
        pairs.push((rs("lti_id"), ropt_str(entry.lti_id.as_deref())));
    }
    if let Some(uids) = user_ids_can_see {
        pairs.push((
            rs("user_ids_that_can_see_responses"),
            R::Array(uids.iter().map(|&id| R::Int(id)).collect()),
        ));
    }
    pairs.push((rs("title"), ropt_str(topic_title)));
    pairs.push((rs("user_short_name"), ropt_str(entry.user_short_name.as_deref())));
    pairs.push((rs("context_short_name"), rs(context_short_name)));
    pairs.push((rs("type"), rs("DiscussionEntry")));
    canvas_core::yaml::encode_ruby(&R::Hash(pairs))
}

fn build_topic_stream_item_yaml_ruby(
    zone: &CalTz,
    topic: &gdisc::DiscussionTopicFullRow,
    extra: &gw7::StreamTopicExtraRow,
    total_root_entries: i64,
    entries: &[gw7::StreamEntryRow],
    context_short_name: &str,
    user_ids_can_see: Option<&[i64]>,
    attachment: Option<(i64, Option<&str>)>,
) -> String {
    let mut tz = TwzBuilder::new(zone);
    let kind_str = if topic.is_announcement() { "Announcement" } else { "DiscussionTopic" };
    let mut pairs: Vec<(R, R)> = vec![
        (rs("id"), R::Int(topic.id)),
        (rs("title"), ropt_str(topic.title.as_deref())),
        (rs("message"), ropt_str(topic.message.as_deref())),
        (rs("context_id"), R::Int(topic.context_id)),
        (rs("context_type"), rs(&topic.context_type)),
        (rs("type"), rs(kind_str)),
        (rs("user_id"), ropt_i64(topic.user_id)),
        (rs("workflow_state"), rs(&topic.workflow_state)),
        (rs("last_reply_at"), tz.time(topic.last_reply_at)),
        (rs("created_at"), tz.time(Some(topic.created_at))),
        (rs("updated_at"), tz.time(Some(topic.updated_at))),
        (rs("delayed_post_at"), tz.time(topic.delayed_post_at)),
        (rs("posted_at"), tz.time(topic.posted_at)),
        (rs("assignment_id"), ropt_i64(topic.assignment_id)),
        (rs("attachment_id"), ropt_i64(topic.attachment_id)),
        (rs("deleted_at"), tz.time(topic.deleted_at)),
        (rs("root_topic_id"), ropt_i64(topic.root_topic_id)),
        (rs("could_be_locked"), R::Bool(topic.could_be_locked)),
        (rs("cloned_item_id"), ropt_i64(topic.cloned_item_id)),
        (rs("context_code"), ropt_str(extra.context_code.as_deref())),
        (rs("position"), ropt_i32(extra.position)),
        (rs("migration_id"), ropt_str(extra.migration_id.as_deref())),
        (rs("old_assignment_id"), ropt_i64(extra.old_assignment_id)),
        (rs("subtopics_refreshed_at"), tz.time(extra.subtopics_refreshed_at)),
        (rs("last_assignment_id"), ropt_i64(extra.last_assignment_id)),
        (rs("external_feed_id"), ropt_i64(extra.external_feed_id)),
        (rs("editor_id"), ropt_i64(topic.editor_id)),
        (rs("podcast_enabled"), R::Bool(topic.podcast_enabled)),
        (rs("podcast_has_student_posts"), R::Bool(topic.podcast_has_student_posts)),
        (rs("require_initial_post"), R::Bool(topic.require_initial_post)),
        (rs("discussion_type"), ropt_str(topic.discussion_type.as_deref())),
        (rs("lock_at"), tz.time(topic.lock_at)),
        (rs("pinned"), R::Bool(topic.pinned)),
        (rs("locked"), R::Bool(topic.locked)),
        (rs("group_category_id"), ropt_i64(topic.group_category_id)),
        (rs("allow_rating"), R::Bool(topic.allow_rating)),
        (rs("only_graders_can_rate"), R::Bool(topic.only_graders_can_rate)),
        (rs("sort_by_rating"), R::Bool(topic.sort_by_rating)),
        (rs("todo_date"), tz.time(topic.todo_date)),
        (rs("is_section_specific"), R::Bool(topic.is_section_specific)),
        (rs("root_account_id"), R::Int(topic.root_account_id)),
        (rs("anonymous_state"), ropt_str(topic.anonymous_state.as_deref())),
        (rs("is_anonymous_author"), R::Bool(topic.is_anonymous_author)),
        (rs("reply_to_entry_required_count"), R::Int(i64::from(topic.reply_to_entry_required_count))),
        (rs("unlock_at"), tz.time(topic.unlock_at)),
        (rs("only_visible_to_overrides"), R::Bool(topic.only_visible_to_overrides)),
        (rs("summary_enabled"), R::Bool(topic.summary_enabled)),
        (rs("edited_at"), tz.time(topic.edited_at)),
        (rs("sort_order"), rs(&topic.sort_order)),
        (rs("sort_order_locked"), R::Bool(topic.sort_order_locked)),
        (rs("expanded"), R::Bool(topic.expanded)),
        (rs("expanded_locked"), R::Bool(topic.expanded_locked)),
        (
            rs("ordered_pinned_posts"),
            R::Array(
                extra
                    .ordered_pinned_posts
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .map(|&id| R::Int(i64::from(id)))
                    .collect(),
            ),
        ),
    ];
    if let Some(uids) = user_ids_can_see {
        pairs.push((
            rs("user_ids_that_can_see_responses"),
            R::Array(uids.iter().map(|&id| R::Int(id)).collect()),
        ));
    }
    pairs.push((rs("total_root_discussion_entries"), R::Int(total_root_entries)));
    let mut entry_vals = Vec::with_capacity(entries.len());
    for e in entries {
        let msg = e.message.as_deref().map(truncate_4k_bytes);
        let mut ep = vec![
            (rs("id"), R::Int(e.id)),
            (rs("message"), ropt_str(msg)),
            (rs("discussion_topic_id"), ropt_i64(e.discussion_topic_id)),
            (rs("user_id"), ropt_i64(e.user_id)),
            (rs("parent_id"), ropt_i64(e.parent_id)),
            (rs("created_at"), tz.time(Some(e.created_at))),
            (rs("updated_at"), tz.time(Some(e.updated_at))),
            (rs("attachment_id"), ropt_i64(e.attachment_id)),
            (rs("workflow_state"), ropt_str(e.workflow_state.as_deref())),
            (rs("deleted_at"), tz.time(e.deleted_at)),
            (rs("migration_id"), ropt_str(e.migration_id.as_deref())),
            (rs("editor_id"), ropt_i64(e.editor_id)),
            (rs("root_entry_id"), ropt_i64(e.root_entry_id)),
            (rs("depth"), ropt_i32(e.depth)),
            (rs("rating_count"), ropt_i32(e.rating_count)),
            (rs("rating_sum"), ropt_i32(e.rating_sum)),
            (rs("root_account_id"), R::Int(e.root_account_id)),
            (rs("legacy"), R::Bool(e.legacy)),
            (rs("include_reply_preview"), R::Bool(e.include_reply_preview)),
            (rs("is_anonymous_author"), R::Bool(e.is_anonymous_author)),
            (rs("quoted_entry_id"), ropt_i64(e.quoted_entry_id)),
            (rs("edited_at"), tz.time(e.edited_at)),
            (rs("pin_type"), ropt_str(e.pin_type.as_deref())),
            (rs("pinned_by_id"), ropt_i64(e.pinned_by_id)),
            (rs("lti_id"), ropt_str(e.lti_id.as_deref())),
        ];
        if let Some(sn) = e.user_short_name.as_deref() {
            ep.push((rs("user_short_name"), rs(sn)));
        }
        entry_vals.push(R::Hash(ep));
    }
    pairs.push((R::Symbol("root_discussion_entries".into()), R::Array(entry_vals)));
    if let Some((att_id, att_name)) = attachment {
        pairs.push((
            R::Symbol("attachment".into()),
            R::Hash(vec![
                (rs("id"), R::Int(att_id)),
                (rs("display_name"), ropt_str(att_name)),
            ]),
        ));
    }
    pairs.push((rs("context_short_name"), rs(context_short_name)));
    pairs.push((rs("user_short_name"), ropt_str(extra.user_short_name.as_deref())));
    canvas_core::yaml::encode_ruby(&R::Hash(pairs))
}

fn truncate_4k_bytes(s: &str) -> &str {
    if s.len() <= 4096 {
        return s;
    }
    let mut end = 4096;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}
