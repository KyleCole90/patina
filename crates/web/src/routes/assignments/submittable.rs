//! `AbstractAssignment#update_submittable`: an assignment save also saves its
//! classic quiz (`online_quiz`) or discussion topic (`discussion_topic`) with
//! the assignment's title, dates and publish state. [`plan`] runs every check
//! before the assignment is written; [`apply`] writes after it.

use canvas_core::yaml::Value as Y;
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

    /// The linked record runs LinkedAttachmentHandler independently of
    /// the assignment. Existing associations can differ between the two.
    pub(super) fn changed_html_owner(&self, new: Option<&str>) -> Option<(&'static str, i64)> {
        match self {
            Linked::Quiz(q) if q.description.as_deref() != new => Some(("Quizzes::Quiz", q.id)),
            Linked::Topic(t) if t.message.as_deref() != new => Some(("DiscussionTopic", t.id)),
            _ => None,
        }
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
}

pub(super) enum Plan {
    /// `quiz.save if quiz.changed?` found nothing to change.
    Unchanged,
    Quiz {
        course_id: i64,
        quiz_id: i64,
        question_count: i32,
        unpublished_count: i32,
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

/// `set_defaults` counts the saved quiz, while `update_assignment` counts
/// the current draft, including edits made since the quiz was published.
async fn quiz_totals(pool: &canvas_db::PgPool, q: &QuizRow) -> Result<(i32, i32, Option<f64>), Fallback> {
    let saved = q.quiz_data.as_deref().map(crate::api::raised::yaml).transpose()?;
    let published = saved
        .as_ref()
        .and_then(Y::as_array)
        .unwrap_or_default()
        .iter()
        .map(|entry| match entry.get("pick_count").and_then(Y::as_i64) {
            Some(pick) => pick as i32,
            None => i32::from(entry.get("question_type").and_then(Y::as_str) != Some("text_only_question")),
        })
        .sum();

    let groups = qdb::list_quiz_groups(pool, q.id).await?;
    let mut draft: i32 = groups.iter().filter_map(|g| g.pick_count).sum();
    let mut points: f64 = groups
        .iter()
        .map(|g| f64::from(g.pick_count.unwrap_or_default()) * g.question_points.unwrap_or_default())
        .sum();
    let questions = qdb::list_active_quiz_questions(pool, q.id).await?;
    let roots = questions.iter().filter(|qq| qq.quiz_group_id.is_none());
    let empty = groups.is_empty() && roots.clone().next().is_none();
    // QuizQuestion#data uses the bank question when its local data is nil.
    let ids: Vec<_> = roots
        .clone()
        .filter(|qq| qq.question_data.is_none())
        .filter_map(|qq| qq.assessment_question_id)
        .collect();
    let bank = qdb::find_assessment_questions_by_ids(pool, &ids).await?;
    for qq in roots {
        let raw = qq.question_data.as_deref().or_else(|| {
            bank.iter()
                .find(|aq| Some(aq.id) == qq.assessment_question_id)?
                .question_data
                .as_deref()
        });
        let data = raw.map(crate::api::raised::yaml).transpose()?.unwrap_or(Y::Nil);
        if matches!(data.get("unsupported"), None | Some(Y::Nil | Y::Bool(false))) {
            draft += i32::from(data.get("question_type").and_then(Y::as_str) != Some("text_only_question"));
            if let Some(pts) = data.get("points_possible") {
                points += pts.as_f64().or_else(|| pts.as_str()?.parse().ok()).unwrap_or_default();
            }
        }
    }
    Ok((published, draft, (!empty).then_some(points)))
}

async fn plan_quiz(pool: &canvas_db::PgPool, q: &QuizRow, a: &Saved<'_>) -> Result<Plan, Fallback> {
    let ws = if a.published { "available" } else { "unpublished" };
    // Publishing regenerates quiz_data and rechecks submissions.
    if q.workflow_state != ws {
        return Err(Fallback("assignment update linked quiz publish state"));
    }
    if !q.is_graded() {
        return Err(Fallback("assignment update linked quiz type"));
    }
    let (question_count, unpublished_count, draft_points) = quiz_totals(pool, q).await?;
    let use_draft = !q.is_published() && !q.is_survey();
    let points_possible = if use_draft {
        draft_points.or(a.points_possible)
    } else {
        a.points_possible
    };
    let dates_diff = q.due_at != a.due_at || q.unlock_at != a.unlock_at || q.lock_at != a.lock_at;
    let dates_changed = a.dates_changed && dates_diff;
    let other_changed = q.title.as_deref() != Some(a.title)
        || q.description.as_deref() != a.description
        || (!dates_changed && dates_diff)
        || q.points_possible != points_possible
        || q.last_assignment_id != q.assignment_id
        || q.assignment_group_id != a.assignment_group_id;
    if !dates_changed && !other_changed {
        return Ok(Plan::Unchanged);
    }
    Ok(Plan::Quiz {
        course_id: a.course_id,
        quiz_id: q.id,
        question_count,
        unpublished_count,
        dates_changed,
        other_changed,
        old_title: q.title.clone().unwrap_or_default(),
        old_description: q.description.clone(),
        old_points_possible: if use_draft {
            draft_points.or(q.points_possible)
        } else {
            q.points_possible
        },
        old_assignment_group_id: q.assignment_group_id,
        title: a.title.to_string(),
        description: a.description.map(str::to_string),
        due_at: a.due_at,
        unlock_at: a.unlock_at,
        lock_at: a.lock_at,
        points_possible,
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
        // missing one (id 0) as it drops an author who can't see the assignment.
        // The save leaves the topic's state alone, so it broadcasts nothing
        let recips = topic_stream::topic_active_participants(pool, &ctx, t.user_id.unwrap_or(0), None, now).await?;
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
        question_count,
        unpublished_count,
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
                question_count: *question_count,
                now,
            },
        )
        .await?;
        sdb::set_unpublished_question_count(pool, *quiz_id, *unpublished_count).await?;
        // process_if_quiz reads the available quiz's points before the
        // date save. A draft first assigns its points in set_defaults.
        let published = before.get("workflow_state").and_then(Y::as_str) == Some("available");
        let mut lead = vec!["assignment_id", "due_at", "lock_at", "unlock_at", "workflow_state"];
        if published {
            lead.push("points_possible");
        }
        lead.extend([
            "quiz_type",
            "ip_filter",
            "time_limit",
            "hide_results",
            "show_correct_answers_at",
            "hide_correct_answers_at",
            "context_type",
            "title",
        ]);
        if !published {
            lead.push("points_possible");
        }
        lead.extend([
            "description",
            "cant_go_back",
            "show_correct_answers_last_attempt",
            "last_assignment_id",
            "require_lockdown_browser_for_results",
            "question_count",
        ]);
        canvas_db::quiz_versions::after_save_leading(pool, Some(&before), *quiz_id, now, &lead).await?;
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
            question_count,
            unpublished_count,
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
                        question_count: *question_count,
                        now,
                    },
                )
                .await?;
                // `update_assignment`'s `set_unpublished_question_count` runs before the version
                sdb::set_unpublished_question_count(pool, *quiz_id, *unpublished_count).await?;
                // update_submittable assigns these attributes on a fresh quiz instance.
                let lead = [
                    "assignment_id",
                    "title",
                    "description",
                    "due_at",
                    "unlock_at",
                    "lock_at",
                    "points_possible",
                    "assignment_group_id",
                    "workflow_state",
                ];
                canvas_db::quiz_versions::after_save_leading(pool, Some(&before), *quiz_id, now, &lead).await?;
                canvas_db::assignments_store::touch_course(pool, *course_id, now).await?;
            }
        }
        Plan::Topic { topic_id, title, message, edited, stream } => {
            sdb::update_topic_from_assignment(pool, *topic_id, title, message.as_deref(), *edited, now).await?;
            if let Some((ctx, recips)) = stream {
                topic_stream::upsert_topic_stream_item_as(
                    pool,
                    ctx,
                    *topic_id,
                    recips,
                    now,
                    crate::routes::graphql::StreamTimes::Assignment,
                    None,
                )
                .await
                .map_err(Fallback::after_write)?;
            }
        }
    }
    Ok(())
}
