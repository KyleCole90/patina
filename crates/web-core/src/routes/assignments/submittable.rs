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

use crate::api::{Call, Fallback};
use canvas_db::discussions_store as ddb;
use crate::routes::discussions;
use crate::routes::discussions::ResolvedContext;
use crate::routes::discussions::topic_stream;

/// The submittable the assignment governs.
pub enum Linked {
    Quiz(QuizRow),
    Topic(DiscussionTopicFullRow),
}

impl Linked {
    /// `submission_types` names one submittable and the update keeps it.
    pub async fn find(pool: &canvas_db::PgPool, assignment_id: i64, sub_types: &str) -> Result<Option<Self>, Fallback> {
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
    pub fn changed_html_owner(&self, new: Option<&str>) -> Option<(&'static str, i64)> {
        match self {
            Linked::Quiz(q) if q.description.as_deref() != new => Some(("Quizzes::Quiz", q.id)),
            Linked::Topic(t) if t.message.as_deref() != new => Some(("DiscussionTopic", t.id)),
            _ => None,
        }
    }

    /// `process_if_quiz`: an available quiz's points win over the assignment's.
    pub fn quiz_points(&self) -> Option<Option<f64>> {
        match self {
            Linked::Quiz(q) if q.workflow_state == "available" => Some(q.points_possible),
            _ => None,
        }
    }
}

/// The assignment as `update_submittable` reads it after the save.
pub struct Saved<'a> {
    pub course_id: i64,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub due_at: Option<crate::time_parse::WideTime>,
    pub unlock_at: Option<crate::time_parse::WideTime>,
    pub lock_at: Option<crate::time_parse::WideTime>,
    pub points_possible: Option<f64>,
    pub assignment_group_id: Option<i64>,
    pub published: bool,
    /// due, unlock or lock changed in this save (`process_if_quiz` saves the quiz first)
    pub dates_changed: bool,
}

pub enum Plan {
    /// `quiz.save if quiz.changed?` found nothing to change.
    Unchanged,
    Quiz {
        course_id: i64,
        quiz_id: i64,
        ungraded_assignment: Option<i64>,
        question_count: i32,
        unpublished_count: i32,
        publication: Option<Option<String>>,
        dates_changed: bool,
        other_changed: bool,
        old_title: String,
        old_description: Option<String>,
        old_points_possible: Option<f64>,
        old_assignment_group_id: Option<i64>,
        title: String,
        description: Option<String>,
        due_at: Option<crate::time_parse::WideTime>,
        unlock_at: Option<crate::time_parse::WideTime>,
        lock_at: Option<crate::time_parse::WideTime>,
        points_possible: Option<f64>,
        assignment_group_id: Option<i64>,
    },
    Topic {
        topic: Box<DiscussionTopicFullRow>,
        edited: bool,
        state_changed: bool,
        stream: Option<ResolvedContext>,
        keep: Option<ResolvedContext>,
        groups: Option<Vec<(i64, String)>>,
    },
}

/// Every check, before any write.
pub async fn plan(
    call: &Call, linked: &Linked, a: &Saved<'_>, now: NaiveDateTime,
    zone: &crate::routes::calendar::tz::CalTz,
) -> Result<Plan, Fallback> {
    match linked {
        Linked::Quiz(q) => plan_quiz(call.ctx.app.db.default_pool(), q, a, now, zone).await,
        Linked::Topic(t) => plan_topic(call, t, a, now).await,
    }
}

/// Question totals for the saved quiz and the editable draft.
pub async fn quiz_totals(pool: &canvas_db::PgPool, q: &QuizRow) -> Result<(i32, i32, Option<f64>), Fallback> {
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

pub async fn plan_quiz(
    pool: &canvas_db::PgPool, q: &QuizRow, a: &Saved<'_>, now: NaiveDateTime,
    zone: &crate::routes::calendar::tz::CalTz,
) -> Result<Plan, Fallback> {
    let ws = if a.published { "available" } else { "unpublished" };
    let (question_count, unpublished_count, draft_points) = quiz_totals(pool, q).await?;
    let use_draft = !q.is_published() && !q.is_survey();
    let publishing = q.workflow_state != ws && a.published;
    let (publication, points_possible, saved_count) = if publishing {
        let (data, pts, count) = crate::routes::quizzes::build_quiz_data_for_publish_in(pool, q, now, zone).await?;
        (Some(Some(data)), pts, count)
    } else {
        let pts = if !a.published && !q.is_survey() { draft_points.or(a.points_possible) } else { a.points_possible };
        ((q.workflow_state != ws).then_some(None), pts, question_count)
    };
    let dates_diff = q.due_at != a.due_at || q.unlock_at != a.unlock_at || q.lock_at != a.lock_at;
    let dates_changed = a.dates_changed && dates_diff;
    let other_changed = publication.is_some() || q.title.as_deref() != Some(a.title)
        || q.description.as_deref() != a.description
        || (!dates_changed && dates_diff)
        || q.points_possible != points_possible
        || q.assignment_group_id != a.assignment_group_id;
    if !dates_changed && !other_changed {
        return Ok(Plan::Unchanged);
    }
    Ok(Plan::Quiz {
        course_id: a.course_id,
        quiz_id: q.id,
        ungraded_assignment: q.assignment_id.filter(|_| !q.is_graded()),
        publication,
        question_count: saved_count,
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

pub async fn plan_topic(call: &Call, t: &DiscussionTopicFullRow, a: &Saved<'_>, now: NaiveDateTime) -> Result<Plan, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let ws = if a.published { "active" } else { "unpublished" };
    let state_changed = t.workflow_state != ws;
    let edited = t.title.as_deref() != Some(a.title) || t.message.as_deref() != a.description;
    let mut topic = Box::new(t.clone());
    topic.workflow_state = ws.into();
    topic.title = Some(a.title.to_string());
    topic.message = a.description.map(str::to_string);
    if topic.discussion_type.is_none() {
        let threaded = super::api_crud::course_feature_enabled(call, a.course_id, "react_discussions_post").await?;
        topic.discussion_type = Some(if threaded { "threaded" } else { "not_threaded" }.into());
    }
    if let Some(lock) = t.lock_at {
        let name = qdb::course_time_zone(pool, a.course_id).await?;
        let zone = crate::routes::calendar::tz::CalTz::known_or_utc(name.as_deref());
        let local = zone.utc_to_local(lock);
        if local.hour() == 0 && local.minute() == 0 {
            topic.lock_at = Some(zone.local_to_utc(super::fancy_midnight(local)));
        }
    }
    let groups = if let Some(category) = t.group_category_id {
        Some(discussions::plan_subtopics(pool, t.id, Some(a.title), Some(category)).await?)
    } else {
        None
    };
    let locked = ddb::topic_locked_by_module(pool, t.id, now).await?;
    let send = a.published && (edited || t.workflow_state == "unpublished")
        && !t.delayed_post_at.is_some_and(|d| d > now) && !t.unlock_at.is_some_and(|d| d > now)
        && t.cloned_item_id.is_none() && !locked && !ddb::topic_in_unpublished_module(pool, t.id).await?;
    let mut keep = None;
    let mut stream = None;
    if send || locked {
        let course = canvas_db::serializer_rows::courses(pool, &[a.course_id]).await?.pop().ok_or(Fallback::NOT_FOUND)?;
        let ctx = ResolvedContext::Course(course);
        if locked {
            keep = Some(ctx);
        } else {
            stream = Some(ctx);
        }
    }
    Ok(Plan::Topic { topic, edited, state_changed, stream, keep, groups })
}

/// `process_if_quiz` (`before_save`): saves quiz dates before the assignment saves and versions.
pub async fn apply_quiz_dates(pool: &canvas_db::PgPool, plan: &Plan, now: NaiveDateTime) -> Result<(), Fallback> {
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
pub async fn apply(call: &Call, plan: &Plan, now: NaiveDateTime) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match plan {
        Plan::Unchanged => {}
        Plan::Quiz {
            course_id,
            quiz_id,
            ungraded_assignment,
            question_count,
            unpublished_count,
            other_changed,
            publication,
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
                if let Some(data) = publication {
                    sdb::set_quiz_publication(pool, *quiz_id, data.as_deref(), now).await?;
                }
                // `update_assignment`'s `set_unpublished_question_count` runs before the version
                sdb::set_unpublished_question_count(pool, *quiz_id, *unpublished_count).await?;
                if let Some(id) = ungraded_assignment {
                    // update_assignment on a practice quiz removes the stale graded link.
                    sdb::unlink_quiz(pool, *quiz_id, false, None, *unpublished_count, now).await?;
                    qdb::soft_delete_assignment(pool, *id, now).await?;
                }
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
                if matches!(publication, Some(Some(_))) {
                    crate::routes::quizzes::common::review_after_publish(pool, *course_id, *quiz_id, now).await.map_err(Fallback::after_write)?;
                }
                canvas_db::assignments_store::touch_course(pool, *course_id, now).await?;
            }
        }
        Plan::Topic { topic, edited, state_changed, stream, keep, groups } => {
            let id = topic.id;
            sdb::update_topic_from_assignment(
                pool, id, topic.title.as_deref().unwrap_or_default(), topic.message.as_deref(), *edited,
                &topic.workflow_state, topic.discussion_type.as_deref().unwrap_or("not_threaded"), topic.lock_at, now,
            ).await?;
            if *state_changed {
                let unpublished = topic.workflow_state == "unpublished";
                if let Some(att) = topic.attachment_id {
                    let locked = unpublished || topic.delayed_post_at.is_some_and(|d| d > now)
                        || topic.lock_at.is_some_and(|d| d < now);
                    ddb::sync_attachment_publish_state(pool, att, locked, now).await?;
                }
                if unpublished {
                    discussions::clear_topic_stream_items(call, pool, id, now).await.map_err(Fallback::after_write)?;
                }
            }
            if *edited {
                canvas_db::modules_rows::sync_content_tags_title(pool, "DiscussionTopic", id, topic.title.as_deref().unwrap_or_default(), now).await?;
            }
            if let Some(ctx) = keep {
                let users = discussions::unlocked_stream_users(call, ctx, id, true).await.map_err(Fallback::after_write)?;
                ddb::delete_topic_stream_instances_except(pool, id, &users).await?;
            }
            if let Some(ctx) = stream {
                // Resolve visibility after the assignment and its overrides have saved.
                let recips = topic_stream::participants_with_visibility(pool, ctx, topic, now).await.map_err(Fallback::after_write)?;
                topic_stream::upsert_topic_stream_item_as(
                    pool, ctx, id, &recips, now,
                    crate::routes::graphql::StreamTimes::Assignment { edited: *edited }, None,
                ).await.map_err(Fallback::after_write)?;
            }
            if let Some(groups) = groups {
                ddb::refresh_subtopics(pool, id, groups, now).await.map_err(Fallback::after_write)?;
            }
        }
    }
    Ok(())
}

/// AbstractAssignment#delete_empty_abandoned_children. Load question data
/// during preflight, before the parent or any other child has changed.
#[derive(Default)]
pub struct Abandoned {
    pub quiz: Option<(QuizRow, i32, Option<f64>)>,
    pub topic: Option<i64>,
}

impl Abandoned {
    pub async fn plan(pool: &canvas_db::PgPool, id: i64, keep: &str) -> Result<Self, Fallback> {
        let mut plan = Self::default();
        if keep != "online_quiz"
            && let Some(id) = sdb::quiz_for_assignment(pool, id).await?
            && let Some(q) = qdb::find_quiz_by_id(pool, id).await?
        {
            let (_, count, points) = quiz_totals(pool, &q).await?;
            plan.quiz = Some((q, count, points));
        }
        if keep != "discussion_topic" {
            plan.topic = sdb::topic_for_assignment(pool, id).await?;
        }
        Ok(plan)
    }

    pub async fn apply(self, pool: &canvas_db::PgPool, now: NaiveDateTime) -> Result<(), Fallback> {
        if let Some((q, count, points)) = self.quiz {
            let before = canvas_db::quiz_versions::snapshot(pool, q.id).await?;
            let available = q.workflow_state == "available";
            let destroy = points.is_none() && !available;
            let draft = (!available && !q.is_survey()).then_some(points.unwrap_or_default());
            sdb::unlink_quiz(pool, q.id, destroy, draft, count, now).await?;
            let mut lead = vec!["assignment_id"];
            if destroy {
                lead.extend(["id", "workflow_state", "deleted_at"]);
            } else {
                lead.push("workflow_state");
                if available {
                    lead.push("points_possible");
                }
                lead.extend(["quiz_type", "ip_filter", "time_limit", "hide_results", "show_correct_answers_at",
                    "hide_correct_answers_at", "context_type", "title"]);
                if !available {
                    lead.push("points_possible");
                }
                lead.extend(["description", "cant_go_back", "show_correct_answers_last_attempt", "last_assignment_id",
                    "require_lockdown_browser_for_results", "question_count", "due_at", "lock_at", "unlock_at"]);
            }
            canvas_db::quiz_versions::after_save_leading(pool, Some(&before), q.id, now, &lead).await?;
        }
        if let Some(id) = self.topic {
            sdb::unlink_topics(pool, id, now).await?;
        }
        Ok(())
    }
}
