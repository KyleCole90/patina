//! `AbstractAssignment#update_submittable`: an assignment save also saves its
//! classic quiz (`online_quiz`) or discussion topic (`discussion_topic`) with
//! the assignment's title, dates and publish state. [`plan`] runs every check
//! before the assignment is written; [`apply`] writes after it.

use canvas_db::assignments_submittable as sdb;
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_discussions::DiscussionTopicFullRow;
use canvas_db::quizzes_store::{self as qdb, QuizRow};
use chrono::{NaiveDateTime, Timelike};

use crate::api::Fallback;
use crate::routes::discussions::ResolvedContext;
use crate::routes::discussions::topic_stream;

/// The submittable the assignment governs.
pub(super) enum Linked {
    Quiz(QuizRow),
    Topic(DiscussionTopicFullRow),
}

impl Linked {
    /// `submission_types` names one submittable and the update keeps it.
    pub(super) async fn find(pool: &canvas_db::PgPool, assignment_id: i64, sub_types: &str) -> Result<Option<Self>, Fallback> {
        Ok(match sub_types {
            "online_quiz" => match sdb::quiz_for_assignment(pool, assignment_id).await? {
                Some(id) => qdb::find_quiz_by_id(pool, id).await?.map(Linked::Quiz),
                None => None,
            },
            "discussion_topic" => match sdb::topic_for_assignment(pool, assignment_id).await? {
                Some(id) => gdisc::find_topic(pool, id).await?.map(Linked::Topic),
                None => None,
            },
            _ => None,
        })
    }

    /// Anything else linked to the assignment, which this port doesn't save.
    pub(super) async fn has_other_links(&self, pool: &canvas_db::PgPool, assignment_id: i64, checkpoints: bool) -> Result<bool, Fallback> {
        Ok(match self {
            Linked::Quiz(q) => sdb::links_besides_quiz(pool, assignment_id, q.id).await?,
            Linked::Topic(t) => canvas_db::assignments_store::assignment_has_submittables_besides(pool, assignment_id, t.id, checkpoints).await?,
        })
    }

    /// `process_if_quiz`: an available quiz's points win over the assignment's.
    pub(super) fn quiz_points(&self) -> Option<Option<f64>> {
        match self {
            Linked::Quiz(q) if q.workflow_state == "available" => Some(q.points_possible),
            _ => None,
        }
    }
}

/// The assignment as `update_submittable` reads it after the save.
pub(super) struct Saved<'a> {
    pub course_id: i64,
    pub assignment_id: i64,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub due_at: Option<NaiveDateTime>,
    pub unlock_at: Option<NaiveDateTime>,
    pub lock_at: Option<NaiveDateTime>,
    pub points_possible: Option<f64>,
    pub assignment_group_id: Option<i64>,
    pub published: bool,
    pub only_visible_to_overrides: bool,
    /// due, unlock or lock changed in this save (`process_if_quiz` saves the quiz first)
    pub dates_changed: bool,
    /// whether the new description introduces any attachment associations
    pub desc_has_associations: bool,
}

pub(super) enum Plan {
    /// `quiz.save if quiz.changed?` found nothing to change.
    Unchanged,
    Quiz {
        course_id: i64,
        quiz_id: i64,
        dates_changed: bool,
        other_changed: bool,
        old_title: String,
        old_description: Option<String>,
        old_points_possible: Option<f64>,
        old_assignment_group_id: Option<i64>,
        title: String,
        description: Option<String>,
        due_at: Option<NaiveDateTime>,
        unlock_at: Option<NaiveDateTime>,
        lock_at: Option<NaiveDateTime>,
        points_possible: Option<f64>,
        assignment_group_id: Option<i64>,
    },
    Topic { topic_id: i64, title: String, message: Option<String>, edited: bool, stream: Option<(ResolvedContext, Vec<i64>)> },
}

/// Every check, before any write.
pub(super) async fn plan(pool: &canvas_db::PgPool, linked: &Linked, a: &Saved<'_>, now: NaiveDateTime) -> Result<Plan, Fallback> {
    match linked {
        Linked::Quiz(q) => plan_quiz(pool, q, a).await,
        Linked::Topic(t) => plan_topic(pool, t, a, now).await,
    }
}

async fn plan_quiz(pool: &canvas_db::PgPool, q: &QuizRow, a: &Saved<'_>) -> Result<Plan, Fallback> {
    let ws = if a.published { "available" } else { "unpublished" };
    // a publish generates quiz data, and an unpublished quiz's points follow its questions
    if q.workflow_state != ws || ws != "available" {
        return Err(Fallback("assignment update linked quiz publish state"));
    }
    if q.quiz_type.as_deref() != Some("assignment") || q.assignment_id != Some(a.assignment_id) {
        return Err(Fallback("assignment update linked quiz type"));
    }
    if sdb::quiz_has_entries(pool, q.id).await? {
        return Err(Fallback("assignment update linked quiz with questions"));
    }
    // attachment associations on the description
    if q.description.as_deref() != a.description && a.desc_has_associations {
        return Err(Fallback("assignment update linked quiz description"));
    }
    let dates_diff = q.due_at != a.due_at || q.unlock_at != a.unlock_at || q.lock_at != a.lock_at;
    let dates_changed = a.dates_changed && dates_diff;
    let other_changed = q.title.as_deref() != Some(a.title)
        || q.description.as_deref() != a.description
        || (!dates_changed && dates_diff)
        || q.points_possible != a.points_possible
        || q.assignment_group_id != a.assignment_group_id;
    if !dates_changed && !other_changed {
        return Ok(Plan::Unchanged);
    }
    Ok(Plan::Quiz {
        course_id: a.course_id,
        quiz_id: q.id,
        dates_changed,
        other_changed,
        old_title: q.title.clone().unwrap_or_default(),
        old_description: q.description.clone(),
        old_points_possible: q.points_possible,
        old_assignment_group_id: q.assignment_group_id,
        title: a.title.to_string(),
        description: a.description.map(str::to_string),
        due_at: a.due_at,
        unlock_at: a.unlock_at,
        lock_at: a.lock_at,
        points_possible: a.points_possible,
        assignment_group_id: a.assignment_group_id,
    })
}

async fn plan_topic(pool: &canvas_db::PgPool, t: &DiscussionTopicFullRow, a: &Saved<'_>, now: NaiveDateTime) -> Result<Plan, Fallback> {
    let ws = if a.published { "active" } else { "unpublished" };
    if t.workflow_state != ws {
        return Err(Fallback("assignment update linked topic publish state"));
    }
    if t.context_type != "Course" || t.group_category_id.is_some() || t.is_section_specific {
        return Err(Fallback("assignment update linked group or section topic"));
    }
    // `default_values`: `fancy_midnight` moves a midnight lock date
    if t.discussion_type.is_none() || t.lock_at.is_some_and(|l| l.hour() == 0 && l.minute() == 0) {
        return Err(Fallback("assignment update linked topic defaults"));
    }
    // attachment associations on the message
    if t.message.as_deref() != a.description && a.desc_has_associations {
        return Err(Fallback("assignment update linked topic message"));
    }
    // `clear_non_applicable_stream_items` checks `locked_by_module?`
    if sdb::topic_in_module(pool, t.id, a.assignment_id).await? {
        return Err(Fallback("assignment update linked topic module item"));
    }
    let edited = t.title.as_deref() != Some(a.title) || t.message.as_deref() != a.description;
    let not_available_yet = t.delayed_post_at.is_some_and(|d| d > now) || t.unlock_at.is_some_and(|d| d > now);
    let should_send = ws == "active" && !not_available_yet && t.cloned_item_id.is_none();
    let stream = if edited && should_send {
        // `active_participants_with_visibility`
        if t.lock_at.is_some_and(|l| l < now)
            || a.only_visible_to_overrides
            || canvas_db::graphql_wave7::has_active_overrides_for_topic(pool, t.id).await?
        {
            return Err(Fallback("assignment update linked topic stream visibility"));
        }
        let course = canvas_db::serializer_rows::courses(pool, &[a.course_id])
            .await?
            .pop()
            .ok_or(Fallback::NOT_FOUND)?;
        let ctx = ResolvedContext::Course(course);
        // `participants` adds the author; the visibility filter below drops a
        // missing one (id 0) as it drops an author who can't see the assignment
        let recips = topic_stream::topic_stream_recipients(pool, &ctx, t.user_id.unwrap_or(0), None, now).await?;
        let mut visible = sdb::course_student_ids_not_inactive(pool, a.course_id).await?;
        visible.extend(sdb::course_participating_admin_ids(pool, a.course_id).await?);
        let recips: Vec<i64> = recips.into_iter().filter(|u| visible.contains(u)).collect();
        Some((ctx, recips))
    } else {
        None
    };
    Ok(Plan::Topic { topic_id: t.id, title: a.title.to_string(), message: a.description.map(str::to_string), edited, stream })
}

/// `process_if_quiz` (`before_save`): saves quiz dates before the assignment saves and versions.
pub(super) async fn apply_quiz_dates(pool: &canvas_db::PgPool, plan: &Plan, now: NaiveDateTime) -> Result<(), Fallback> {
    if let Plan::Quiz {
        course_id,
        quiz_id,
        dates_changed: true,
        old_title,
        old_description,
        old_points_possible,
        old_assignment_group_id,
        due_at,
        unlock_at,
        lock_at,
        ..
    } = plan
    {
        let before = canvas_db::quiz_versions::snapshot(pool, *quiz_id).await?;
        sdb::update_quiz_from_assignment(
            pool,
            &sdb::QuizFromAssignment {
                quiz_id: *quiz_id,
                title: old_title,
                description: old_description.as_deref(),
                due_at: *due_at,
                unlock_at: *unlock_at,
                lock_at: *lock_at,
                points_possible: *old_points_possible,
                assignment_group_id: *old_assignment_group_id,
                question_count: 0,
                now,
            },
        )
        .await?;
        sdb::set_unpublished_question_count(pool, *quiz_id, 0).await?;
        canvas_db::quiz_versions::after_save(pool, Some(&before), *quiz_id, now).await?;
        canvas_db::assignments_store::touch_course(pool, *course_id, now).await?;
    }
    Ok(())
}

/// `update_submittable`'s save, after the assignment's.
pub(super) async fn apply(pool: &canvas_db::PgPool, plan: &Plan, now: NaiveDateTime) -> Result<(), Fallback> {
    match plan {
        Plan::Unchanged => {}
        Plan::Quiz {
            course_id,
            quiz_id,
            other_changed,
            title,
            description,
            due_at,
            unlock_at,
            lock_at,
            points_possible,
            assignment_group_id,
            ..
        } => {
            if *other_changed {
                let before = canvas_db::quiz_versions::snapshot(pool, *quiz_id).await?;
                sdb::update_quiz_from_assignment(
                    pool,
                    &sdb::QuizFromAssignment {
                        quiz_id: *quiz_id,
                        title,
                        description: description.as_deref(),
                        due_at: *due_at,
                        unlock_at: *unlock_at,
                        lock_at: *lock_at,
                        points_possible: *points_possible,
                        assignment_group_id: *assignment_group_id,
                        question_count: 0,
                        now,
                    },
                )
                .await?;
                // `update_assignment`'s `set_unpublished_question_count` runs before the version
                sdb::set_unpublished_question_count(pool, *quiz_id, 0).await?;
                canvas_db::quiz_versions::after_save(pool, Some(&before), *quiz_id, now).await?;
                canvas_db::assignments_store::touch_course(pool, *course_id, now).await?;
            }
        }
        Plan::Topic { topic_id, title, message, edited, stream } => {
            sdb::update_topic_from_assignment(pool, *topic_id, title, message.as_deref(), *edited, now).await?;
            if let Some((ctx, recips)) = stream {
                topic_stream::upsert_topic_stream_item(pool, ctx, *topic_id, recips, now)
                    .await
                    .map_err(crate::api::Fallback::after_write)?;
            }
        }
    }
    Ok(())
}
