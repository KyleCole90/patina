//! ContentTag#update_asset_workflow_state! for individual and bulk updates.
//! Plan the asset change before the first tag save, then apply it and its
//! sibling tag changes on the same connection.
use canvas_db::modules_rows::{self as mdb, ContentTagRow, CourseRow};
use chrono::NaiveDateTime;

use crate::api::{Call, Fallback};
use crate::routes::assignments;

pub(super) enum Change {
    Assignment(i64),
    Attachment(i64),
    Discussion(i64, Option<i64>),
    Quiz(i64, Option<i64>, Option<(String, Option<f64>, i32)>),
    // The single-item action has already saved the tag when it calls
    // Attachment#unpublish!, which does not exist. Bulk locks it directly.
    MissingUnpublish,
}

pub(super) struct Plan {
    change: Change,
    shard: i64,
}

pub(super) enum Decision {
    TagOnly,
    Change(Plan),
    Blocked(&'static str),
}

/// `publish_failure_reason` for a course file: its folder is hidden, or
/// the course requires usage rights the file lacks.
async fn attachment_block(
    pool: &canvas_db::PgPool,
    course: &CourseRow,
    folder_id: Option<i64>,
    no_usage_rights: bool,
) -> Result<Option<&'static str>, Fallback> {
    if let Some(fid) = folder_id {
        let folders = canvas_db::modules_html_rows::folders_by_ids(pool, &[fid]).await?;
        if folders.iter().any(|f| f.hidden == Some(true)) {
            return Ok(Some("file_in_hidden_folder"));
        }
    }
    let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
    let required = crate::page::env_helpers::course_inherited_bool(course.settings.as_deref(), &chain, "usage_rights_required", false);
    Ok((no_usage_rights && required).then_some("usage_rights_required"))
}

/// The reason the API reports for a published file tag after a module
/// publish (`publish_failure_reason` is asked of every tag, published or not).
pub(super) async fn published_attachment_warning(
    call: &Call,
    course: &CourseRow,
    tag: &ContentTagRow,
) -> Result<Option<&'static str>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let (Some(id), "Attachment") = (tag.content_id, tag.content_type_str()) else {
        return Ok(None);
    };
    let rows = mdb::attachments_meta(pool, &[id]).await?;
    let Some(a) = rows.get(&id) else {
        return Ok(None);
    };
    attachment_block(pool, course, a.folder_id, a.usage_rights_json.is_none()).await
}

pub(super) async fn plan(
    call: &Call,
    course: &CourseRow,
    tag: &ContentTagRow,
    publish: bool,
    bulk: bool,
) -> Result<Decision, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some(id) = tag.content_id else {
        return Ok(Decision::TagOnly);
    };
    let change = match tag.content_type_str() {
        "Assignment" => {
            let rows = mdb::assignments_basic_meta(pool, &[id]).await?;
            let Some(row) = rows.get(&id).filter(|a| a.context_id == course.id) else {
                return Ok(Decision::TagOnly);
            };
            if publish && !matches!(row.workflow_state.as_str(), "published" | "unpublished") {
                return Ok(Decision::Blocked("unpublishable"));
            }
            if !publish && mdb::assignment_ids_with_submissions(pool, &[id]).await?.contains(&id) {
                return Ok(Decision::Blocked("unpublishable"));
            }
            if publish == (row.workflow_state == "published") {
                return Ok(Decision::TagOnly);
            }
            Change::Assignment(id)
        }
        "Attachment" => {
            let rows = mdb::attachments_meta(pool, &[id]).await?;
            let Some(a) = rows
                .get(&id)
                .filter(|a| a.context_type.as_deref() == Some("Course") && a.context_id == Some(course.id))
            else {
                return Ok(Decision::TagOnly);
            };
            if !publish && !a.can_unpublish() {
                return Ok(Decision::Blocked("unpublishable"));
            }
            if bulk && publish && tag.unpublished() {
                if let Some(reason) = attachment_block(pool, course, a.folder_id, a.usage_rights_json.is_none()).await? {
                    return Ok(Decision::Blocked(reason));
                }
            } else if publish && a.locked != Some(true) {
                return Ok(Decision::TagOnly);
            }
            if !publish && !bulk {
                Change::MissingUnpublish
            } else {
                Change::Attachment(id)
            }
        }
        "DiscussionTopic" => {
            let Some(row) = canvas_db::discussions_store::find_topic(pool, "Course", course.id, id, true).await? else {
                return Ok(Decision::TagOnly);
            };
            if !publish {
                let blocked = if let Some(aid) = row.assignment_id {
                    mdb::assignment_ids_with_submissions(pool, &[aid]).await?.contains(&aid)
                } else {
                    mdb::discussion_ids_with_student_entries(pool, course.id, &[id])
                        .await?
                        .contains(&id)
                };
                if blocked {
                    return Ok(Decision::Blocked("unpublishable"));
                }
            }
            if publish == row.published() {
                return Ok(Decision::TagOnly);
            }
            Change::Discussion(id, row.assignment_id)
        }
        "Quizzes::Quiz" | "Quiz" => {
            let Some(q) = canvas_db::quizzes_store::find_course_quiz(pool, course.id, id).await? else {
                return Ok(Decision::TagOnly);
            };
            if !publish
                && (mdb::quiz_ids_with_submissions(pool, &[id]).await?.contains(&id)
                    || !mdb::assignment_ids_with_submissions(pool, q.assignment_id.as_slice())
                        .await?
                        .is_empty())
            {
                return Ok(Decision::Blocked("unpublishable"));
            }
            if publish == q.is_published() {
                return Ok(Decision::TagOnly);
            }
            let data = if publish {
                Some(crate::routes::quizzes::build_quiz_data_for_publish(pool, &q, call.ctx.clock.now_naive()).await?)
            } else {
                None
            };
            Change::Quiz(id, q.assignment_id, data)
        }
        _ => return Ok(Decision::TagOnly),
    };
    Ok(Decision::Change(Plan {
        change,
        shard: canvas_db::default_shard_id(pool).await?,
    }))
}

#[derive(Default)]
pub(super) struct Effects {
    recalculate: bool,
    clear_topics: Vec<i64>,
    missing_unpublish: bool,
}

impl Effects {
    pub(super) async fn apply(
        &mut self,
        tx: &mut canvas_db::PgConnection,
        course: &CourseRow,
        tag: i64,
        state: &str,
        plan: Plan,
        now: NaiveDateTime,
    ) -> Result<(), Fallback> {
        let publish = state == "active";
        let (kind, id, assignment) = match plan.change {
            Change::MissingUnpublish => {
                self.missing_unpublish = true;
                return Ok(());
            }
            Change::Attachment(id) => {
                if mdb::publish_attachment(tx, id, course.id, publish, now).await? {
                    crate::file_store::enqueue_infer_encoding(tx, id, plan.shard, now).await?;
                }
                ("Attachment", id, None)
            }
            Change::Assignment(id) => ("Assignment", id, Some(id)),
            Change::Discussion(id, aid) => {
                mdb::publish_topic(tx, id, course.id, publish, now).await?;
                if !publish {
                    self.clear_topics.push(id);
                }
                ("DiscussionTopic", id, aid)
            }
            Change::Quiz(id, aid, data) => {
                mdb::publish_classic_quiz(tx, id, course.id, data, now)
                    .await
                    .map_err(Fallback::after_write)?;
                ("Quizzes::Quiz", id, aid)
            }
        };
        if let Some(aid) = assignment {
            let asg_state = if publish { "published" } else { "unpublished" };
            if mdb::update_assignment_workflow_state_conn(tx, course.id, aid, asg_state, now)
                .await
                .map_err(Fallback::after_write)?
            {
                assignments::refresh_participation_counts_in(tx, plan.shard, course.id, 1, now).await?;
                self.recalculate = true;
            }
        }
        let touched = mdb::sync_content_tags_workflow_state_conn(tx, kind, id, tag, state, now).await?;
        mdb::touch_context_modules_conn(tx, &touched, now).await?;
        mdb::touch_course_conn(tx, course.id, now).await?;
        Ok(())
    }

    pub(super) async fn finish(self, call: &Call, course: &CourseRow, now: NaiveDateTime) -> Result<(), Fallback> {
        if self.missing_unpublish {
            return Err(Fallback::after_write(crate::after_write::RubyError {
                class: "NoMethodError",
                message: "undefined method 'unpublish!' for an instance of Attachment".into(),
            }));
        }
        let pool = call.ctx.app.db.default_pool();
        for id in self.clear_topics {
            crate::routes::discussions::clear_topic_stream_items(call, pool, id, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        if self.recalculate {
            assignments::recompute_student_scores(
                call.ctx.app.test_mode,
                pool,
                course.id,
                assignments::RecomputeFrom::AfterSave,
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
        }
        Ok(())
    }
}
