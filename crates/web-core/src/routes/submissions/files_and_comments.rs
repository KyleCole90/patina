//! The part of `routes::submissions::files_and_comments` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/submissions/files_and_comments.rs.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::submissions_rows as sdb;
use canvas_jobs::ruby as ruby_jobs;
use canvas_jobs::ruby::shard_id_from_default;
use canvas_policy::ids::AccountId;
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use serde_json::{Value, json};

use super::{SubPerm, sub_encryption_key, sub_jwt_key};
use crate::api::{Call, Fallback};
use crate::file_store::LocalStore;
use crate::routes::courses::{Outcome, view};

#[derive(Clone, Copy)]
pub enum ZipSource {
    Assignment(i64),
    Quiz(i64, Option<i64>),
}

/// Api::V1::Submission#submission_zip, after the controller's own
/// authorization. For quizzes, anonymity comes from the linked assignment
/// but the zip belongs to the quiz and expires on a new finished attempt.
pub async fn submission_zip(
    call: &Call, course_id: i64, root_acct: i64, source: ZipSource, wants_json: bool,
) -> Outcome {
    let viewer = call.ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?.user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();
    let (kind, segment, id, assignment) = match source {
        ZipSource::Assignment(id) => ("Assignment", "assignments", id, Some(id)),
        ZipSource::Quiz(id, aid) => ("Quizzes::Quiz", "quizzes", id, aid),
    };
    let anonymous = if let Some(aid) = assignment {
        // Compute `assignment.anonymize_students?`
        let need = AssignmentNeed {
            course: Some(course_id),
            assignments: vec![aid],
            users: vec![viewer],
            viewer: Some(viewer),
            ..AssignmentNeed::default()
        };
        let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
        let asg_row = &rows.assignments[&aid];
        let (mut agscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
        agscope.accounts.push(AccountId(domain_root));
        let mut aperm = SubPerm::load(call, &agscope, &cw_scope, None).await?;
        let ek = sub_encryption_key(call)?;
        let jk = sub_jwt_key()?;
        aperm
            .ask(|p| {
                let v = view(call, p, &rows.base);
                let av = AssignmentView {
                    view: &v,
                    rows: &rows,
                    encryption_key: &ek,
                    jwt_key: jk,
                };
                canvas_serializers::submissions_ext::assignment_anonymize_students(&av, asg_row)
            })
            .await?
    } else {
        false
    };

    let mut atts = sdb::find_submission_zip_attachments(pool, kind, id, viewer).await?;
    let mut attachment = atts.pop();

    // whether the kept zip is stale, decided before anything is destroyed
    let mut stale_att = None;
    if let Some(ref att) = attachment {
        let mut stale = att.locked.unwrap_or(false) != anonymous;
        if let Some(created) = att.created_at {
            if created < now - chrono::Duration::days(1) {
                stale = true;
            }
            if !stale {
                if let Some(max_sub) =
                    match source {
                        ZipSource::Assignment(aid) => sdb::assignment_max_submission_submitted_at(pool, aid).await?,
                        ZipSource::Quiz(qid, _) => sdb::quiz_max_finished_at(pool, qid).await?,
                    }
                {
                    if created < max_sub {
                        stale = true;
                    }
                }
            }
            if !stale {
                if let Some(max_enr) =
                    sdb::course_user_max_enrollment_updated_at(pool, course_id, viewer)
                        .await?
                {
                    if created < max_enr {
                        stale = true;
                    }
                }
            }
        }
        if stale {
            stale_att = Some(att.id);
        }
    }
    // a kept zip that's ready is a download (`safe_send_file` or a redirect to
    // the stored file): decided before the older zips are destroyed
    let kept_zipped =
        stale_att.is_none() && attachment.as_ref().is_some_and(|a| a.workflow_state.as_deref() == Some("zipped"));
    for id in atts.iter().map(|a| a.id).chain(stale_att) {
        crate::routes::files::purge_generated_attachment(call, id).await.map_err(Fallback::after_write)?;
    }
    if stale_att.is_some() {
        attachment = None;
    }
    if kept_zipped && !wants_json {
        if let Some(ref a) = attachment {
            let store = LocalStore::from_env(call.ctx.app.test_mode).map_err(Fallback::after_write)?;
            let fname = a.filename.as_deref().unwrap_or("submissions.zip");
            if let Ok(bytes) = store.read(a.id, fname) {
                let mut res = Response::new(axum::body::Body::from(bytes));
                *res.status_mut() = StatusCode::OK;
                let ct = a.content_type.as_deref().unwrap_or("application/zip");
                if let Ok(v) = HeaderValue::from_str(ct) {
                    res.headers_mut().insert(header::CONTENT_TYPE, v);
                }
                let disp = format!("inline; filename=\"{}\"", fname.replace('"', ""));
                if let Ok(v) = HeaderValue::from_str(&disp) {
                    res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
                }
                res.headers_mut().insert(
                    header::HeaderName::from_static("content-transfer-encoding"),
                    HeaderValue::from_static("binary"),
                );
                return Ok(res);
            }
        }
    }

    let att = match attachment {
        Some(a) => a,
        None => {
            let uuid = random_attachment_token();
            let created = sdb::create_submission_zip_attachment(
                pool,
                kind,
                id,
                viewer,
                root_acct,
                anonymous,
                &uuid,
                now,
            )
            .await?;
            // `touch_context_if_appropriate`
            canvas_db::files_store::touch_context(pool, kind, id, now)
                .await
                .map_err(Fallback::after_write)?;
            let default_shard = canvas_db::default_shard_id(pool).await?;
            let shard_id = shard_id_from_default(default_shard);
            let (job, opts) = ruby_jobs::content_zipper_process_attachment(created.id, shard_id);
            // `ContentZipper.delay` from the controller: `Rails.env.local?` records `Sender::Other`
            let job = if call.ctx.app.test_mode {
                match job {
                    ruby_jobs::RubyJob::PerformableMethod(pm) => {
                        ruby_jobs::RubyJob::PerformableMethod(pm.sender(ruby_jobs::Sender::Other))
                    }
                    other => other,
                }
            } else {
                job
            };
            let mut conn = pool.acquire().await.map_err(canvas_db::Error::from)?;
            ruby_jobs::enqueue(&mut conn, &job, &opts, now)
                .await
                .map_err(Fallback::after_write)?;
            created
        }
    };

    let loc = format!("{}/courses/{course_id}/{segment}/{id}", call.origin);
    if att.workflow_state.as_deref() == Some("zipped") {
        return Ok(call.json(zip_attachment_json(&att, now)));
    }
    // `flash[:notice]` before `respond_to`, for every format
    let msg = "File zipping still in process...";
    let res = if wants_json { call.json(zip_attachment_json(&att, now)) } else { crate::redirect::found(&loc) };
    return Ok(crate::routes::auth::session_cookie::with_flash(&call.ctx, res, "notice", msg));
}

pub fn random_attachment_token() -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let bytes = super::super::auth::crypto::random_bytes::<40>();
    bytes
        .iter()
        .map(|b| CHARS[(*b as usize) % CHARS.len()] as char)
        .collect()
}

pub fn zip_human_size(size: i64) -> String {
    if size < 0 { return format!("{size} Bytes"); }
    if size == 1 { return "1 Byte".to_string(); }
    if size < 1024 { return format!("{size} Bytes"); }
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut val = size as f64 / 1024.0;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < UNITS.len() { val /= 1024.0; idx += 1; }
    let formatted = if val >= 100.0 { format!("{val:.0}") } else if val >= 10.0 { format!("{val:.1}") } else { format!("{val:.2}") };
    let trimmed = if formatted.contains(".") { formatted.trim_end_matches("0").trim_end_matches(".").to_string() } else { formatted };
    format!("{trimmed} {}", UNITS[idx])
}

pub fn zip_attachment_json(att: &sdb::SubmissionZipAttachmentRow, now: chrono::NaiveDateTime) -> Value {
    let opt_t = |dt: Option<chrono::NaiveDateTime>| {
        dt.map(|d| Value::String(crate::api::json::time(d.and_utc())))
            .unwrap_or(Value::Null)
    };
    let locked = att.locked.unwrap_or(false)
        || att.lock_at.is_some_and(|la| la <= now)
        || att.unlock_at.is_some_and(|ua| ua > now);
    let mut m = serde_json::Map::new();
    m.insert("id".into(), json!(att.id));
    m.insert("context_id".into(), json!(att.context_id));
    m.insert("context_type".into(), json!(att.context_type));
    m.insert("size".into(), json!(att.size));
    m.insert("folder_id".into(), json!(att.folder_id));
    m.insert("content_type".into(), json!(att.content_type));
    m.insert("filename".into(), json!(att.filename));
    m.insert("display_name".into(), json!(att.display_name));
    m.insert("created_at".into(), opt_t(att.created_at));
    m.insert("updated_at".into(), opt_t(att.updated_at));
    m.insert("workflow_state".into(), json!(att.workflow_state));
    m.insert("user_id".into(), json!(att.user_id));
    m.insert("locked".into(), json!(att.locked));
    m.insert("file_state".into(), json!(att.file_state));
    m.insert("deleted_at".into(), opt_t(att.deleted_at));
    m.insert("position".into(), json!(att.position));
    m.insert("lock_at".into(), opt_t(att.lock_at));
    m.insert("unlock_at".into(), opt_t(att.unlock_at));
    m.insert("could_be_locked".into(), json!(att.could_be_locked));
    m.insert("root_attachment_id".into(), json!(att.root_attachment_id));
    m.insert("cloned_item_id".into(), json!(att.cloned_item_id));
    m.insert("migration_id".into(), json!(att.migration_id));
    m.insert("media_entry_id".into(), json!(att.media_entry_id));
    m.insert("md5".into(), json!(att.md5));
    m.insert("encoding".into(), json!(att.encoding));
    m.insert("need_notify".into(), json!(att.need_notify));
    m.insert("upload_error_message".into(), json!(att.upload_error_message));
    m.insert("replacement_attachment_id".into(), json!(att.replacement_attachment_id));
    m.insert("usage_rights_id".into(), json!(att.usage_rights_id));
    m.insert("modified_at".into(), opt_t(att.modified_at));
    m.insert("viewed_at".into(), opt_t(att.viewed_at));
    m.insert("instfs_uuid".into(), json!(att.instfs_uuid));
    m.insert("root_account_id".into(), json!(att.root_account_id));
    m.insert("category".into(), json!(att.category));
    m.insert("word_count".into(), json!(att.word_count));
    m.insert("visibility_level".into(), json!(att.visibility_level));
    m.insert("only_visible_to_overrides".into(), json!(att.only_visible_to_overrides));
    m.insert(
        "mime_class".into(),
        json!(canvas_serializers::attachment::mime_class(att.content_type.as_deref())),
    );
    m.insert("currently_locked".into(), json!(locked));
    if att.workflow_state.as_deref() == Some("zipped") {
        let readable = att
            .size
            .map(zip_human_size)
            .unwrap_or_else(|| "size unknown".to_string());
        m.insert("readable_size".into(), json!(readable));
    }
    json!({ "attachment": Value::Object(m) })
}

/// Shared SubmissionComment policy and callbacks for REST and GraphQL.
pub struct CommentAction {
    pub can_update: bool,
    pub can_delete: bool,
    pub avatars_on: bool,
    sub_id: i64,
    assignment_id: i64,
    course_id: i64,
    root_account_id: i64,
    owner: i64,
    posted: bool,
    post_manually: bool,
    author_is_acct_admin: bool,
    audit: bool,
}

impl CommentAction {
    pub async fn load(
        call: &Call,
        comment: &sdb::SubmissionCommentRow,
        sub_id: i64,
    ) -> Result<Self, Fallback> {
        use canvas_policy::ids::{CourseId, UserId};
        use canvas_serializers::submissions_ext::assignment_post_manually;
        let viewer = call
            .ctx
            .login
            .as_ref()
            .ok_or(Fallback::LOGIN_REQUIRED)?
            .user
            .id;
        let pool = call.ctx.app.db.default_pool();
        let domain_root = call.ctx.domain_root_account.id;
        let now = call.ctx.clock.now_naive();
        let need = AssignmentNeed {
            submissions: vec![sub_id],
            users: comment.author_id.into_iter().collect(),
            viewer: Some(viewer),
            ..AssignmentNeed::default()
        };
        let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
        let sub = &rows.submissions[&sub_id];
        let asg = &rows.assignments[&sub.assignment_id];
        let course_id = asg.context_id;
        let root_account_id = comment.root_account_id.unwrap_or(asg.root_account_id);

        let (gs, cw) = rows.policy_scopes(Some(viewer), domain_root);
        let mut perm = SubPerm::load(call, &gs, &cw, None).await?;
        let ek = sub_encryption_key(call)?.to_string();
        let jk = sub_jwt_key()?;
        let (can_update, can_delete, post_manually, author_is_acct_admin) = perm
            .ask(|p| {
                let c = &p.facts.courses[&CourseId(course_id)];
                let me = Some(UserId(viewer));
                let is_author = comment.author_id == Some(viewer);
                let grader = p.grants(c, me, "manage_grades");
                let v = view(call, p, &rows.base);
                let av = AssignmentView {
                    view: &v,
                    rows: &rows,
                    encryption_key: &ek,
                    jwt_key: jk,
                };
                let pm = assignment_post_manually(&av, asg);
                let acct_adm = comment.author_id.is_some_and(|aid| {
                    crate::routes::speedgrader::common::course_account_membership_allows(
                        p,
                        c,
                        UserId(aid),
                        None,
                    )
                });
                (
                    is_author && (comment.draft || grader),
                    (is_author && comment.draft) || grader,
                    pm,
                    acct_adm,
                )
            })
            .await?;
        let avatars_on = rows.base.accounts.get(&root_account_id).map_or(true, |a| {
            canvas_serializers::submissions_ext::avatars_service_enabled(
                a.row.allowed_services.as_deref(),
            )
        });

        Ok(Self {
            can_update,
            can_delete,
            avatars_on,
            sub_id,
            assignment_id: asg.id,
            course_id,
            root_account_id,
            owner: sub.user_id,
            posted: sub.posted_at.is_some(),
            post_manually,
            author_is_acct_admin,
            audit: asg.moderated_grading || asg.anonymous_grading.unwrap_or(false),
        })
    }

    pub async fn update(
        &self,
        call: &Call,
        comment: sdb::SubmissionCommentRow,
        sanitized_new_text: Option<String>,
        new_draft: Option<bool>,
        updating_user: Option<i64>,
    ) -> Result<sdb::SubmissionCommentRow, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        let cid = comment.id;
        let Self {
            sub_id,
            assignment_id,
            course_id,
            post_manually,
            author_is_acct_admin,
            ..
        } = *self;
        let effective_draft = new_draft.unwrap_or(comment.draft);
        let publishing_draft = comment.draft && !effective_draft;
        let text_changed = sanitized_new_text
            .as_deref()
            .is_some_and(|txt| comment.comment.as_deref() != Some(txt));
        let draft_changed = new_draft.is_some_and(|d| d != comment.draft);
        let mut updated = comment.clone();
        if updated.author_name.is_none() {
            let author = if let Some(id) = updated.author_id {
                canvas_db::users_rows::find_user(pool, id).await?.and_then(|u| u.short_name.or(u.name))
            } else { None };
            updated.author_name = Some(match author {
                Some(name) => name,
                None => {
                    let locale = crate::api::locale::infer(&call.ctx, crate::api::locale::Context::None).await?;
                    crate::i18n::t_inferred(&locale, "Someone", &[])
                }
            });
        }
        if text_changed || draft_changed || updated.author_name != comment.author_name {
            let set_edited =
                text_changed && comment.comment.as_deref().is_some_and(|s| !s.is_empty());
            sdb::update_submission_comment_with_author(
                pool,
                cid,
                sanitized_new_text.as_deref(),
                new_draft,
                set_edited,
                now,
                updated.author_name.as_deref(),
            )
            .await?;
            if let Some(ref txt) = sanitized_new_text {
                updated.comment = Some(txt.clone());
            }
            if let Some(d) = new_draft {
                updated.draft = d;
            }
            if set_edited {
                updated.edited_at = Some(now);
            }
            updated.updated_at = Some(now);
            if draft_changed {
                if let Some(ref gcid) = comment.group_comment_id {
                    let sibs = sdb::update_group_comment_siblings_draft(
                        pool,
                        assignment_id,
                        gcid,
                        cid,
                        updated.draft,
                        now,
                    )
                    .await
                    .map_err(Fallback::after_write)?;
                    if publishing_draft {
                        for (_, sib_sub_id, sib_hidden, sib_pg_id) in sibs {
                            if !sib_hidden && sib_pg_id.is_none() {
                                let _ =
                                    sdb::refresh_submission_comments_count(pool, sib_sub_id).await;
                            }
                        }
                    }
                }
            }
            if !updated.draft && self.audit && updating_user.is_some() && (text_changed || publishing_draft) {
                let (ev_type, payload) = if publishing_draft {
                    (
                        "submission_comment_created",
                        serde_json::json!({
                            "id": cid,
                            "comment": updated.comment,
                            "author_id": updated.author_id,
                            "provisional_grade_id": updated.provisional_grade_id,
                            "anonymous": updated.anonymous,
                        }),
                    )
                } else {
                    (
                        "submission_comment_updated",
                        serde_json::json!({
                            "id": cid,
                            "comment": [comment.comment, updated.comment],
                        }),
                    )
                };
                sdb::insert_anonymous_or_moderation_event(
                    pool,
                    assignment_id,
                    Some(sub_id),
                    updating_user,
                    ev_type,
                    &payload.to_string(),
                    now,
                )
                .await
                .map_err(Fallback::after_write)?;
            }
        }

        if !updated.hidden.unwrap_or(false) && updated.provisional_grade_id.is_none() {
            sdb::refresh_submission_comments_count(pool, sub_id).await?;
        }
        if publishing_draft {
            if !self.posted && !post_manually {
                if let Some(aid) = updated.author_id {
                    let is_instructor = author_is_acct_admin
                        || canvas_db::submissions_grading::is_course_instructor(
                            pool, course_id, aid,
                        )
                        .await?;
                    if is_instructor {
                        // `post_submissions`' `recalculate_module_progressions`, inline
                        crate::routes::modules::module_action::with_module_actions(
                            &call.ctx,
                            canvas_db::submissions_grading::post_submission_for_comment(
                                pool,
                                assignment_id,
                                course_id,
                                sub_id,
                                now,
                            ),
                        )
                        .await?
                        .map_err(crate::api::Fallback::after_write)?;
                    }
                }
            }
        }

        Ok(updated)
    }

    pub async fn destroy(
        &self,
        call: &Call,
        comment: &sdb::SubmissionCommentRow,
        updating_user: Option<i64>,
    ) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        let cid = comment.id;
        let Self {
            sub_id,
            assignment_id,
            course_id,
            root_account_id,
            post_manually,
            ..
        } = *self;
        // The initial count uses the secondary connection, before the
        // transaction that deletes this comment becomes visible there.
        let before = sdb::compute_unread_submission_count(pool, course_id, self.owner).await?;
        sdb::delete_submission_comment(
            pool,
            cid,
            comment.submission_id,
            comment.hidden.unwrap_or(false),
            comment.provisional_grade_id,
            now,
        )
        .await?;
        if let Some(ref gcid) = comment.group_comment_id {
            let sibs = sdb::delete_group_comment_siblings(pool, assignment_id, gcid, cid)
                .await
                .map_err(Fallback::after_write)?;
            for (_, sib_sub_id, sib_hidden, sib_pg_id) in sibs {
                if !sib_hidden && sib_pg_id.is_none() {
                    let _ = sdb::refresh_submission_comments_count(pool, sib_sub_id).await;
                }
            }
        }
        if !comment.draft && self.audit && updating_user.is_some() {
            let payload = serde_json::json!({ "id": cid }).to_string();
            sdb::insert_anonymous_or_moderation_event(
                pool,
                assignment_id,
                comment.submission_id,
                updating_user,
                "submission_comment_deleted",
                &payload,
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
        }

        let has_unread = sdb::submission_has_unread_comments(pool, sub_id, self.owner).await?;
        let content_posted = if post_manually { self.posted } else { true };
        sdb::participate_submission_counted(
            pool,
            sub_id,
            course_id,
            self.owner,
            root_account_id,
            "comment",
            if has_unread { "unread" } else { "read" },
            content_posted,
            Some(before),
            now,
        )
        .await?;

        Ok(())
    }
}
