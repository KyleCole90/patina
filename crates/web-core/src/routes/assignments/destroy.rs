//! The part of `routes::assignments::destroy` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/destroy.rs.

use canvas_db::assignment_versions as av;
use canvas_db::assignments_store as store;
use canvas_db::outcomes_rubrics_writes as rubric_writes;

use crate::api::{Call, Fallback};
use crate::routes::quizzes::common::QuizTagsDestroy;

/// `rubric_association.destroy if active_rubric_association?`: the
/// assignment's first grading association, soft-deleted with its
/// callbacks. No updating user is set, so no audit event is written.
pub struct RubricUnlink {
    pub assoc_id: i64,
    pub rubric_id: i64,
    pub context_type: String,
    pub context_id: i64,
    /// `update_assignment_points`: the rubric's points, which the association's
    /// save assigns to this same (already deleted) record and saves
    pub points: Option<f64>,
    pub points_before: Option<f64>,
    /// `assert_uniqueness`: the other grading associations, `(id, rubric_id)`
    pub replaced: Vec<(i64, i64)>,
}

impl RubricUnlink {
    /// Checked before any write.
    pub async fn plan(
        pool: &canvas_db::PgPool,
        asg_id: i64,
        asg_points: Option<f64>,
    ) -> Result<Option<Self>, Fallback> {
        let Some(link) = canvas_db::rubric_assessments_extra::assignment_grading_rubric_association(pool, asg_id)
            .await?
            .filter(|r| r.workflow_state == "active")
        else {
            return Ok(None);
        };
        let rubric = rubric_writes::find_rubric_full(pool, link.rubric_id).await?.ok_or(Fallback::NOT_FOUND)?;
        // `update_assignment_points`: the association's object is this same
        // record, so its save is the assignment's deleted save
        let points = rubric.points_possible.filter(|p| link.use_for_grading == Some(true) && asg_points != Some(*p));
        // `assert_uniqueness` destroys every other grading association
        let replaced = rubric_writes::other_grading_rubric_associations(pool, "Assignment", asg_id, Some(link.id)).await?;
        Ok(Some(Self {
            assoc_id: link.id,
            rubric_id: link.rubric_id,
            context_type: link.context_type,
            context_id: link.context_id,
            points,
            points_before: asg_points,
            replaced,
        }))
    }

    /// The rubric's points and the assignment's before, when the
    /// association's save folds them into the deleted save.
    pub fn folded_points(&self) -> Option<(f64, Option<f64>)> {
        self.points.map(|p| (p, self.points_before))
    }

    /// `SoftDeletable#destroy`: the deleted save, `update_alignments` (no
    /// outcomes once deleted) and `update_rubric` (the association count,
    /// and the rubric's own destroy once nothing uses it).
    pub async fn apply(
        self,
        call: &Call,
        asg_id: i64,
        root_account_id: i64,
        now: chrono::NaiveDateTime,
    ) -> Result<(), Fallback> {
        let pool = call.ctx.app.db.default_pool();
        rubric_writes::ra_soft_delete(pool, self.assoc_id, now).await?;
        if !self.replaced.is_empty() {
            use crate::routes::outcomes_rubrics::{common::Perm, rubrics_writes};
            let perm = Perm::load(
                call,
                canvas_policy::enrollment_facts::GroupScope::default(),
                &canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope::default(),
            )
            .await
            .map_err(Fallback::after_write)?;
            rubrics_writes::replace_other_grading_associations(&perm, pool, &self.replaced, self.rubric_id, now).await?;
        }
        rubric_writes::sync_content_outcome_alignments(
            pool, "Assignment", asg_id, &self.context_type, self.context_id, root_account_id, &[], now,
        )
        .await
        .map_err(Fallback::after_write)?;
        rubric_writes::update_rubric_association_count(pool, self.rubric_id, now).await.map_err(Fallback::after_write)?;
        rubric_writes::destroy_rubric_if_unused(pool, self.rubric_id, now).await.map_err(Fallback::after_write)?;
        Ok(())
    }
}

/// A sub-assignment's destroy save, loaded through its parent's `sub_assignments`.
pub const SUB_LEAD: &[&str] = &[
    "parent_assignment_id",
    "workflow_state",
    "id",
    "final_grader_id",
    "grader_count",
    "grader_names_visible_to_final_grader",
    "grader_comments_visible_to_graders",
    "graders_anonymous_to_graders",
];

/// `each_submission_type { |s| s.destroy }`: the linked item destroyed after
/// the assignment's save, with its own `ContentTag.delete_for`.
pub enum Submittable {
    Topic(i64, &'static str, QuizTagsDestroy),
    Page(Box<canvas_db::pages_store::WikiPageRow>, bool),
    Quiz(i64, QuizTagsDestroy),
}

/// What `AbstractAssignment#destroy` will write, checked before any write.
pub struct DestroyPlan {
    pub children: Vec<i64>,
    pub peer: Option<i64>,
    pub linked: Vec<Submittable>,
    pub tags: QuizTagsDestroy,
    pub rubric: Option<RubricUnlink>,
    pub sub_rubrics: Vec<Option<RubricUnlink>>,
}

impl DestroyPlan {
    /// `deleted_topic`: the graded topic whose own `destroy` runs this one
    /// after its deleted save, so `each_submission_type` skips it.
    pub async fn plan(
        call: &Call,
        course_id: i64,
        existing: &store::AssignmentWriteMeta,
        asg_id: i64,
        deleted_topic: Option<i64>,
    ) -> Result<Self, Fallback> {
        Self::plan_cascade(call, course_id, existing, asg_id, deleted_topic, None).await
    }

    /// Quiz#destroy saves the deleted quiz before calling assignment.destroy.
    /// Plan against that future state so the cascade skips the same quiz.
    pub async fn for_quiz(
        call: &Call,
        course_id: i64,
        existing: &store::AssignmentWriteMeta,
        quiz_id: i64,
    ) -> Result<Self, Fallback> {
        Self::plan_cascade(call, course_id, existing, existing.id, None, Some(quiz_id)).await
    }

    pub async fn plan_cascade(
        call: &Call,
        course_id: i64,
        existing: &store::AssignmentWriteMeta,
        asg_id: i64,
        deleted_topic: Option<i64>,
        deleting_quiz: Option<i64>,
    ) -> Result<Self, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    // before_soft_delete destroys checkpoint children first, then the
    // peer review child. Only the former clear has_sub_assignments.
    let mut children: Vec<i64> = canvas_db::checkpoint_writes::active_checkpoints(pool, asg_id).await?
        .into_iter().map(|(id, _)| id).collect();
    let peer = store::peer_review_sub_for_parent(pool, asg_id).await?.map(|s| s.id);
    children.extend(peer);

    let mut linked = Vec::new();
    if let Some(id) = canvas_db::assignments_submittable::topic_for_assignment(pool, asg_id).await?
        && deleted_topic != Some(id)
        && let Some(topic) = canvas_db::discussions_store::find_topic(pool, "Course", course_id, id, true).await?
    {
        let kind = if topic.is_announcement() { "Announcement" } else { "DiscussionTopic" };
        linked.push(Submittable::Topic(id, kind, QuizTagsDestroy::plan_for(call, course_id, "DiscussionTopic", id).await?));
    }
    if let Some((id, _)) = store::find_quiz_for_assignment(pool, asg_id).await?
        && deleting_quiz != Some(id)
    {
        linked.push(Submittable::Quiz(id, QuizTagsDestroy::plan_for(call, course_id, "Quizzes::Quiz", id).await?));
    }
    if let Some((id, _, _)) = store::find_wiki_page_for_assignment(pool, asg_id).await?
        && let Some(row) = store::find_course_wiki_page(pool, course_id, &id.to_string()).await?
        && let Some(page) = canvas_db::pages_store::find_page_by_id(pool, row.wiki_id, id, false).await?
        && let Some(course) = canvas_db::serializer_rows::courses(pool, &[course_id]).await?.pop()
    {
        let (enabled, _, _) = super::page_assignment::settings(call, &course).await?;
        if enabled {
            let permanent = crate::routes::quizzes::common::site_admin_feature_enabled(call, "permanent_page_links").await?;
            linked.push(Submittable::Page(Box::new(page), permanent));
        }
    }
    let tags = QuizTagsDestroy::plan_for(call, course_id, "Assignment", asg_id).await?;
    let rubric = RubricUnlink::plan(pool, asg_id, existing.points_possible).await?;
    let mut sub_rubrics = Vec::new();
    {
        for sub in &children {
            // a `SubAssignment` row
            let points = canvas_db::submissions_grading::load_grading_assignment(pool, *sub).await?.and_then(|a| a.points_possible);
            sub_rubrics.push(RubricUnlink::plan(pool, *sub, points).await?);
        }
    }
    Ok(Self { children, peer, linked, tags, rubric, sub_rubrics })
    }

    /// The writes. `lead` overrides the deleted save's version lead; `wrote`
    /// says the caller already wrote, so any fallback answers Rails' 500.
    #[allow(clippy::too_many_arguments)]
    pub async fn apply(
        self,
        call: &Call,
        course: &canvas_db::serializer_rows::Course,
        existing: &store::AssignmentWriteMeta,
        asg_id: i64,
        lead: Option<&[&str]>,
        wrote: bool,
        now: chrono::NaiveDateTime,
    ) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Self { children, peer, linked, tags, rubric, sub_rubrics } = self;
    let guard = |wrote: bool| move |f: Fallback| if wrote { Fallback::after_write(f) } else { f };
    // `ContentTag.delete_for(self)`: the first write; a fallback after any
    // write answers Rails' 500
    tags.run(call, now).await.map_err(guard(wrote))?;
    let mut wrote = wrote || !tags.is_empty();
    // the association's `touch_association` touches this same record: the
    // save's version then leads with `updated_at`
    let lead: &[&str] = if let Some(lead) = lead {
        lead
    } else if existing.points_possible.is_none() && existing.grading_type.as_deref() == Some("not_graded") {
        &["context_id", "workflow_state", "id", "points_possible", "final_grader_id", "grader_count",
          "grader_names_visible_to_final_grader", "grader_comments_visible_to_graders", "graders_anonymous_to_graders", "grading_type"]
    } else if rubric.is_some() {
        &["context_id", "workflow_state", "id", "updated_at"]
    } else {
        &[
            "context_id",
            "workflow_state",
            "id",
            "final_grader_id",
            "grader_count",
            "grader_names_visible_to_final_grader",
            "grader_comments_visible_to_graders",
            "graders_anonymous_to_graders",
        ]
    };
    let folded_points = rubric.as_ref().and_then(RubricUnlink::folded_points);
    if let Some(rubric) = rubric {
        rubric.apply(call, asg_id, course.root_account_id, now).await.map_err(guard(wrote))?;
        wrote = true;
    }
    {
        for (sub, rubric) in children.iter().zip(sub_rubrics) {
            let mut sub_lead = SUB_LEAD.to_vec();
            if Some(*sub) == peer {
                sub_lead.push("submission_types");
            }
            let sub_points = rubric.as_ref().and_then(RubricUnlink::folded_points);
            if let Some(rubric) = rubric {
                rubric.apply(call, *sub, course.root_account_id, now).await.map_err(guard(wrote))?;
                wrote = true;
            }
            store::destroy_assignment_conditional_release(pool, *sub, now).await.map_err(|e| guard(wrote)(e.into()))?;
            wrote = true;
            store::destroy_assignment_extra_cascades(pool, *sub, now).await.map_err(|e| guard(wrote)(e.into()))?;
            if let Some((points, before)) = sub_points {
                canvas_db::assignments_submittable::set_points_possible_column(pool, *sub, points)
                    .await
                    .map_err(Fallback::after_write)?;
                super::api_crud::destroy_assignment_saves_folded(call, course.id, *sub, existing.assignment_group_id, &sub_lead, before, now)
                    .await
                    .map_err(Fallback::after_write)?;
            } else {
                super::destroy_assignment_saves(call, course.id, course.root_account_id, *sub, existing.assignment_group_id, &sub_lead, now)
                    .await
                    .map_err(guard(wrote))?;
            }
        }
    }
    store::destroy_assignment_conditional_release(pool, asg_id, now).await.map_err(|e| guard(wrote)(e.into()))?;
    wrote = true;
    store::destroy_assignment_extra_cascades(pool, asg_id, now).await.map_err(|e| guard(wrote)(e.into()))?;
    if let Some((points, before)) = folded_points {
        canvas_db::assignments_submittable::set_points_possible_column(pool, asg_id, points).await.map_err(Fallback::after_write)?;
        super::api_crud::destroy_assignment_saves_folded(call, course.id, asg_id, existing.assignment_group_id, lead, before, now)
            .await
            .map_err(Fallback::after_write)?;
    } else {
        super::destroy_assignment_saves(call, course.id, course.root_account_id, asg_id, existing.assignment_group_id, lead, now)
            .await
            .map_err(guard(wrote))?;
    }
    if existing.has_sub_assignments && children.iter().any(|id| Some(*id) != peer) {
        // the sub-assignments' `sync_parent_has_sub_flag` (after commit): `update!` on
        // the same record, so its version keeps the destroy's leading keys
        canvas_db::assignments_submittable::clear_has_sub_assignments(pool, asg_id, now).await.map_err(Fallback::after_write)?;
        let post = av::load_attrs(pool, asg_id).await.map_err(Fallback::after_write)?;
        let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
        av::insert_version(&mut tx, asg_id, &post.version_yaml(lead), now).await.map_err(Fallback::after_write)?;
        tx.commit().await.map_err(Fallback::after_write)?;
    }
    for item in linked {
        match item {
        Submittable::Topic(topic_id, kind, topic_tags) => {
            // `DiscussionTopic#destroy`: its tags, then its deleted save; its own
            // `assignment.destroy` is skipped since the assignment is already deleted
            topic_tags.run(call, now).await.map_err(Fallback::after_write)?;
            let test_mode = call.ctx.app.test_mode;
            canvas_db::discussions_store::soft_delete_topic(pool, topic_id, "Course", course.id, kind, test_mode, now)
                .await
                .map_err(Fallback::after_write)?;
            if !test_mode {
                crate::routes::discussions::clear_topic_stream_items(call, pool, topic_id, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
        Submittable::Quiz(quiz_id, quiz_tags) => {
            quiz_tags.run(call, now).await.map_err(Fallback::after_write)?;
            // loaded through the assignment's `has_one :quiz`
            canvas_db::quizzes_store::soft_delete_quiz(pool, quiz_id, now, &["assignment_id", "id", "workflow_state", "deleted_at"])
                .await
                .map_err(Fallback::after_write)?;
        }
        Submittable::Page(page, permanent) => {
            let lead = ["assignment_id", "publish_at", "context_type", "title", "old_assignment_id", "body", "revised_at"];
            crate::routes::pages::delete_page_rows(call, &page, "Course", course.id, permanent, &lead)
                .await.map_err(Fallback::after_write)?;
        }
        }
    }
    Ok(())
}
}
