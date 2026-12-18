//! The part of `routes::context_pages::undelete` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/context_pages/undelete.rs.

use chrono::NaiveDateTime;
use serde_json::{Value, json};
use crate::api;
use crate::api::Fallback;

use canvas_db::undelete_rows::{self as udb, RecordKind};
use crate::api::Call;
use crate::page;
use crate::routes::assignments::NewAssignmentSave;
use crate::routes::calendar::tz::CalTz;

pub fn serialized_column(row: &mut Value, name: &str, default: Value) -> Result<(), Fallback> {
    row[name] = match row[name].as_str() {
        Some(raw) if !raw.is_empty() => api::raised::yaml_json_utc(&api::raised::yaml(raw)?)?,
        _ => default,
    };
    Ok(())
}

/// ActiveRecord::Base#as_json, shared by ContextController and the
/// ActiveModel::Error base in Canvas Career validation.
pub fn model_json(kind: RecordKind, mut row: Value, zone: &CalTz) -> Result<Value, Fallback> {
        match kind {
            RecordKind::Group => {
                row["stuck_sis_fields"] = json!(row["stuck_sis_fields"].as_str().unwrap_or("").split(',')
                    .filter(|s| !s.is_empty()).collect::<Vec<_>>());
            }
            RecordKind::Assignment => {
                row.as_object_mut().expect("assignment").shift_remove("type");
                for key in ["lti_resource_link_title", "lti_resource_link_url", "lti_resource_link_custom_params",
                    "lti_resource_link_lookup_uuid", "line_item_resource_id", "line_item_tag"] {
                    row[key] = Value::Null;
                }
                if row["time_zone_edited"].is_null() { row["time_zone_edited"] = json!(""); }
                serialized_column(&mut row, "integration_data", json!({}))?;
                serialized_column(&mut row, "allowed_extensions", json!([]))?;
                row["turnitin_settings"] = Value::Object(canvas_serializers::assignment::turnitin_settings(
                    row["turnitin_settings"].as_str(), "immediate")?);
            }
            RecordKind::DiscussionTopic => {
                row.as_object_mut().expect("topic").shift_remove("type");
            }
            RecordKind::Collaboration => {
                row.as_object_mut().expect("collaboration").shift_remove("type");
                serialized_column(&mut row, "data", Value::Null)?;
            }
            RecordKind::Quiz => {
                serialized_column(&mut row, "quiz_data", Value::Null)?;
            }
            _ => {}
        }
        // ActiveRecord::Base#as_json applies serialization_excludes, including
        // the file verifier, to the response from ContextController.
        let excludes: &[&str] = match kind {
            RecordKind::Enrollment => &["uuid", "computed_final_score", "computed_current_score"],
            RecordKind::Quiz => &["access_code"],
            RecordKind::Collaboration => &["uuid"],
            RecordKind::Attachment => &["uuid", "namespace"],
            _ => &[],
        };
        for key in excludes {
            row.as_object_mut().expect("restore row").shift_remove(*key);
        }
        for (key, v) in row.as_object_mut().expect("row_to_json object") {
            if key.ends_with("_at") && let Some(s) = v.as_str()
                && let Ok(t) = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
            {
                *v = json!(crate::time_parse::oj_time(zone, t));
            }
        }
        Ok(row)
}


struct EnrollmentState {
    user: i64,
    state: String,
    start: Option<crate::time_parse::WideTime>,
    end: Option<crate::time_parse::WideTime>,
}

/// `restore` of a deleted record and the records restored with it
/// (`undelete_item`, `Assignment#restore`).
pub struct Restore {
    context: &'static str,
    cid: i64,
    quiz_before: Option<canvas_db::assignment_versions::RowAttrs>,
    enrollment: Option<EnrollmentState>,
    children: Vec<Restore>,
    id: i64,
    kind: RecordKind,
    state: &'static str,
    root: i64,
    pub json: Value,
    version: Option<String>,
    students: Option<NewAssignmentSave>,
}

impl Restore {
    #[allow(clippy::too_many_arguments)]
    pub async fn plan(
        call: &Call,
        context: &'static str,
        cid: i64,
        id: i64,
        kind: RecordKind,
        from_group: bool,
        from: Option<RecordKind>,
        zone: &CalTz,
    ) -> Result<Option<Self>, Fallback> {
        Self::plan_in(call, context, cid, id, kind, from_group, from, zone, true).await
    }

    /// `Assignment#restore` on a row `Assignment.find` loaded (no context
    /// association assigned, so its version doesn't lead with `context_id`).
    pub async fn plan_found(call: &Call, cid: i64, id: i64, zone: &CalTz) -> Result<Option<Self>, Fallback> {
        Self::plan_in(call, "Course", cid, id, RecordKind::Assignment, false, None, zone, false).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn plan_in(
        call: &Call,
        context: &'static str,
        cid: i64,
        id: i64,
        kind: RecordKind,
        from_group: bool,
        from: Option<RecordKind>,
        zone: &CalTz,
        scoped: bool,
    ) -> Result<Option<Self>, Fallback> {
        let pool = call.ctx.app.db.default_pool();
        let Some((_, raw)) = udb::model_records(pool, kind, context, cid, &[id]).await?.pop() else {
            return Ok(None);
        };
        let now = call.ctx.clock.now_naive();
        let mut row = crate::routes::pages::json::stored_json(&raw)?;
        let root = row["root_account_id"].as_i64().unwrap_or(call.ctx.domain_root_account.id);
        let mut version = None;
        let mut students = None;
        let mut quiz_before = None;
        let mut enrollment = None;
        let mut related = Vec::new();
        let assignment = row["assignment_id"].as_i64();
        if context == "Course" && from != Some(RecordKind::Assignment)
            && matches!(kind, RecordKind::WikiPage | RecordKind::DiscussionTopic | RecordKind::Quiz)
            && row["root_topic_id"].is_null()
            && let Some(aid) = assignment
        {
            related.push(("Course", cid, RecordKind::Assignment, aid));
        }
        let state = match kind {
            RecordKind::LearningOutcome => return Err(Fallback::NOT_FOUND),
            RecordKind::Group => {
                row["deleted_at"] = Value::Null;
                "available"
            }
            RecordKind::WikiPage => {
                row["revised_at"] = json!(crate::time_parse::oj_time(zone, now));
                "unpublished"
            }
            RecordKind::DiscussionTopic => {
                let graded = if let Some(aid) = assignment {
                    canvas_db::assignments_store::assignment_has_student_submissions(pool, aid).await?
                        || canvas_db::assignments_store::assignment_subs_have_student_submissions(pool, aid).await?
                } else {
                    udb::student_topic_entries(pool, id).await?
                };
                if row["root_topic_id"].is_null() {
                    for (ctx, child_ctx, child) in udb::child_topics(pool, id).await? {
                        if ctx == "Group" {
                            related.push(("Group", child_ctx, RecordKind::DiscussionTopic, child));
                        }
                    }
                }
                if graded { "active" } else { "unpublished" }
            }
            RecordKind::Module => {
                for key in ["prerequisites", "completion_requirements", "completion_events"] {
                    serialized_column(&mut row, key, json!([]))?;
                }
                "unpublished"
            }
            RecordKind::Assignment => {
                use canvas_db::assignment_versions as versions;
                let course = canvas_db::courses_rows::course_by_id(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
                let chain = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
                let pages = page::env_helpers::course_inherited_bool(course.settings.as_deref(), &chain, "conditional_release", false);
                for (child, child_id) in udb::submittables(pool, id, pages).await? {
                    if Some(child) != from {
                        related.push(("Course", cid, child, child_id));
                    }
                }
                let state = if canvas_db::assignments_store::assignment_has_student_submissions(pool, id).await? {
                    "published"
                } else {
                    "unpublished"
                };
                if row["workflow_state"] != state {
                    let mut attrs = versions::load_attrs(pool, id).await?;
                    attrs.set("workflow_state", canvas_core::yaml::Value::Str(state.into()));
                    attrs.set("updated_at", versions::yaml_time(now));
                    if !zone.is_utc() { attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t)); }
                    // Quiz#update_assignment saves without versioning before
                    // restore(:quiz). DiscussionTopic writes the linked
                    // assignment's title and type before setting its state.
                    if from != Some(RecordKind::Quiz) {
                        let mut leading = match from {
                            Some(RecordKind::DiscussionTopic) => vec!["title", "submission_types"],
                            _ if from_group => vec!["assignment_group_id"],
                            _ if !scoped => vec![],
                            _ => vec!["context_id"],
                        };
                        leading.push("workflow_state");
                        if from == Some(RecordKind::DiscussionTopic) { leading.push("description"); }
                        leading.extend(["final_grader_id", "grader_count",
                            "grader_names_visible_to_final_grader", "grader_comments_visible_to_graders", "graders_anonymous_to_graders"]);
                        version = Some(attrs.version_yaml(&leading));
                    }
                    students = Some(NewAssignmentSave::plan(call, cid, "undelete assignment late policy").await?);
                }
                state
            }
            RecordKind::Rubric => {
                use canvas_db::assignment_versions as versions;
                if row["workflow_state"] != "active" {
                    let mut attrs = versions::load_table_attrs(pool, "rubrics", id).await?;
                    if let Some(raw) = row["data"].as_str() {
                        attrs.set("data", api::raised::yaml(raw)?);
                    }
                    attrs.set("workflow_state", canvas_core::yaml::Value::Str("active".into()));
                    attrs.set("updated_at", versions::yaml_time(now));
                    if !zone.is_utc() { attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t)); }
                    version = Some(attrs.version_yaml(&["context_id", "workflow_state", "context_code"]));
                }
                serialized_column(&mut row, "data", json!([]))?;
                "active"
            }
            RecordKind::RubricAssociation => "active",
            RecordKind::Collaboration => {
                "active"
            }
            RecordKind::Enrollment => {
                use canvas_db::enrollments_store as store;
                let course = store::course_by_id(pool, cid).await?.ok_or(Fallback::NOT_FOUND)?;
                let section_id = row["course_section_id"].as_i64().ok_or(Fallback::NOT_FOUND)?;
                let section = store::section_by_id(pool, section_id).await?.ok_or(Fallback::NOT_FOUND)?;
                let term = store::term_by_id(pool, course.root_account_id, course.enrollment_term_id).await?;
                let overrides = store::term_overrides(pool, &[course.enrollment_term_id]).await?;
                let time = |key: &str| row[key].as_str().and_then(|s| crate::time_parse::db_cast(s).ok().flatten());
                let (state, start, end) = crate::routes::enrollments::compute_enrollment_state(
                    "active", row["type"].as_str().unwrap_or_default(), time("start_at"), time("end_at"),
                    &course, &section, term.as_ref(), &overrides, now,
                );
                enrollment = Some(EnrollmentState { user: row["user_id"].as_i64().ok_or(Fallback::NOT_FOUND)?, state, start, end });
                row["completed_at"] = Value::Null;
                "active"
            }
            RecordKind::Quiz => {
                quiz_before = Some(canvas_db::quiz_versions::snapshot(pool, id).await?);
                if let Some(aid) = assignment { row["last_assignment_id"] = json!(aid); }
                if canvas_db::quizzes_store::quiz_has_student_submissions(pool, id).await? { "available" } else { "unpublished" }
            }
            RecordKind::Attachment => {
                let at = |key: &str| row[key].as_str().and_then(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f").ok());
                let locked = row["locked"] == true || at("lock_at").is_some_and(|t| now > t)
                    || at("unlock_at").is_some_and(|t| now < t);
                row["currently_locked"] = json!(locked);
                row["mime_class"] = json!(canvas_serializers::attachment::mime_class(row["content_type"].as_str()));
                if let Some(folder) = row["folder_id"].as_i64() {
                    let names = canvas_db::files_store::active_display_names_in_folder(pool, folder, id).await?;
                    let name = row["display_name"].as_str().unwrap_or("File");
                    row["display_name"] = json!(crate::file_store::make_unique_filename(name, &names, 1));
                }
                "available"
            }
        };
        let mut children = Vec::new();
        for (ctx, child_ctx, child, child_id) in related {
            if let Some(plan) = Box::pin(Self::plan(call, ctx, child_ctx, child_id, child, false, Some(kind), zone)).await? {
                children.push(plan);
            }
        }
        let column = if kind == RecordKind::Attachment { "file_state" } else { "workflow_state" };
        if row[column] != state {
            row[column] = json!(state);
            row["updated_at"] = json!(crate::time_parse::oj_time(zone, now));
        }
        let row = model_json(kind, row, zone)?;
        Ok(Some(Self { context, cid, id, kind, state, root, json: row, version, students, children, quiz_before, enrollment }))
    }

    /// The entire plan has been checked before the first save. Callback
    /// failures here are answered locally, including for nested restores.
    pub async fn apply(&self, call: &Call, zone: &CalTz) -> Result<(), Fallback> {
        use canvas_db::{assignments_store as assignments, pages_store as pages};
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        let id = self.id;
        let page = if self.kind == RecordKind::WikiPage {
            let wid = self.json["wiki_id"].as_i64().ok_or(Fallback::NOT_FOUND)?;
            pages::find_page_by_explicit_id(pool, wid, id).await?
        } else { None };
        let mut tx = pool.begin().await.map_err(api::raised::db_err)?;
        let cid = self.cid;
        if self.kind == RecordKind::Module {
            udb::restore_module_tags(&mut tx, id, now).await?;
        }
        if self.kind == RecordKind::DiscussionTopic && self.json["is_section_specific"] == true {
            udb::restore_topic_sections(&mut tx, id, now).await?;
        }
        udb::restore_state(&mut tx, self.kind, self.context, cid, id, self.state, now).await?;
        match self.kind {
            RecordKind::Assignment => {
                udb::restore_assignment_links(&mut tx, id, now).await?;
                if let Some(yaml) = &self.version {
                    canvas_db::assignment_versions::insert_version(&mut tx, id, yaml, now).await?;
                }
            }
            RecordKind::WikiPage => {
                let mut pg = page.ok_or(Fallback::AFTER_WRITE)?;
                let wid = pg.wiki_id;
                pg.workflow_state = self.state.into();
                pg.updated_at = now;
                pg.revised_at = Some(now);
                let yaml = crate::routes::pages::json::page_version_yaml(&mut tx, &pg, false,
                    &["wiki_id", "context_id", "context_type", "url", "publish_at", "title", "body", "revised_at"], zone).await?;
                pages::insert_version(&mut tx, id, &yaml, now).await?;
                pages::touch_wiki_and_context(&mut tx, wid, self.context, cid, now).await?;
            }
            RecordKind::Rubric => {
                if let Some(yaml) = &self.version {
                    canvas_db::assignment_versions::insert_typed_version(&mut tx, "Rubric", id, yaml, i32::MAX, now).await?;
                }
                udb::restore_rubric_associations(&mut tx, id, now).await?;
            }
            RecordKind::Enrollment => {
                use canvas_db::enrollments_store as store;
                let e = self.enrollment.as_ref().expect("planned enrollment");
                store::upsert_enrollment_state(&mut tx, id, self.root, &e.state, e.start, e.end, false, now).await?;
                store::touch_user(&mut tx, e.user, now).await?;
            }
            RecordKind::Attachment => {
                if self.json["encoding"].is_null() && self.json["content_type"].as_str().is_some_and(|s| s.contains("text")) {
                    let shard = canvas_db::default_shard_id(pool).await?;
                    crate::file_store::enqueue_infer_encoding(&mut tx, id, shard, now).await?;
                }
                if let Some(folder) = self.json["folder_id"].as_i64() {
                    udb::restore_attachment_folders(&mut tx, folder, now).await?;
                }
            }
            _ => {}
        }
        if self.context == "Group" && self.kind != RecordKind::WikiPage {
            canvas_db::groups_collab_store::touch_groups(&mut tx, &[cid], now).await?;
        }
        tx.commit().await?;
        if let Some(before) = &self.quiz_before {
            canvas_db::quiz_versions::after_save_in_zone(pool, Some(before), id, now, &["context_id", "workflow_state"], |attrs| {
                if !zone.is_utc() { attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t)); }
            }).await?;
        }
        if self.kind == RecordKind::Attachment && let Some(name) = self.json["display_name"].as_str() {
            canvas_db::files_store::update_attachment_display_name(pool, id, name).await?;
        }
        if self.context == "Course" && !matches!(self.kind, RecordKind::WikiPage | RecordKind::Rubric) {
            assignments::touch_course(pool, cid, now).await?;
        }
        if let Some(save) = &self.students {
            assignments::touch_assignment_group_of(pool, id, now).await?;
            save.refresh_students(call, cid, self.root, id, call.ctx.login.as_ref().map(|l| l.user.id),
                "rust:context#undelete_item", now).await?;
        }
        for child in &self.children {
            Box::pin(child.apply(call, zone)).await.map_err(Fallback::after_write)?;
        }
        Ok(())
    }
}
