//! Group 3 notification templates: assignments, checkpoints, grading,
//! submissions, submission comments, annotations, quizzes, rubrics, and peer
//! reviews (25 templates).

use canvas_db::PgPool;
use canvas_jobs::worker::JobError;
use canvas_web_core::notifications as mail;
use canvas_web_core::redirect::html_escape;
use chrono::NaiveDateTime;

use super::ctx::{
    PathKind, RenderCtx, RenderedParts, format_score, load_context, load_user_name, readable_size,
};

#[derive(Debug, Clone)]
struct AssignmentRow {
    id: i64,
    context_type: String,
    context_id: i64,
    title: String,
    due_at: Option<NaiveDateTime>,
    points_possible: Option<f64>,
    anonymous_grading: bool,
    anonymous_instructor_annotations: bool,
    anonymous_peer_reviews: bool,
    parent_assignment_id: Option<i64>,
    sub_assignment_tag: Option<String>,
    grading_type: String,
    hide_in_gradebook: bool,
    course_name: String,
    root_account_id: i64,
}

#[derive(Debug, Clone)]
struct SubmissionRow {
    id: i64,
    assignment_id: i64,
    user_id: i64,
    group_id: Option<i64>,
    score: Option<f64>,
    grade: Option<String>,
    excused: bool,
    workflow_state: String,
    submitted_at: Option<NaiveDateTime>,
    graded_at: Option<NaiveDateTime>,
    finished_at: Option<NaiveDateTime>,
    anonymous_id: String,
    quiz_id: Option<i64>,
}

async fn load_assignment(pool: &PgPool, id: i64) -> Result<Option<AssignmentRow>, JobError> {
    let row: Option<(
        i64,
        Option<String>,
        i64,
        Option<String>,
        Option<NaiveDateTime>,
        Option<f64>,
        Option<bool>,
        Option<bool>,
        Option<bool>,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<bool>,
    )> = sqlx::query_as(
        "SELECT id, context_type, context_id, title, due_at, points_possible,
                anonymous_grading, anonymous_instructor_annotations, anonymous_peer_reviews,
                parent_assignment_id, sub_assignment_tag, grading_type, hide_in_gradebook
           FROM assignments WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let ctx_type = r.1.unwrap_or_else(|| "Course".into());
    let ctx_info = load_context(pool, &ctx_type, r.2).await?;
    Ok(Some(AssignmentRow {
        id: r.0,
        context_type: ctx_type,
        context_id: r.2,
        title: r.3.unwrap_or_default(),
        due_at: r.4,
        points_possible: r.5,
        anonymous_grading: r.6.unwrap_or(false),
        anonymous_instructor_annotations: r.7.unwrap_or(false),
        anonymous_peer_reviews: r.8.unwrap_or(false),
        parent_assignment_id: r.9,
        sub_assignment_tag: r.10,
        grading_type: r.11.unwrap_or_else(|| "points".into()),
        hide_in_gradebook: r.12.unwrap_or(false),
        course_name: ctx_info.as_ref().map(|c| c.name.clone()).unwrap_or_default(),
        root_account_id: ctx_info.map(|c| c.root_account_id).unwrap_or(0),
    }))
}

async fn load_submission_or_quiz_submission(
    pool: &PgPool,
    asset_class: &str,
    id: i64,
) -> Result<Option<SubmissionRow>, JobError> {
    if asset_class == "Quizzes::QuizSubmission" {
        let row: Option<(
            i64,
            i64,
            i64,
            Option<i64>,
            Option<f64>,
            Option<String>,
            Option<NaiveDateTime>,
            Option<NaiveDateTime>,
        )> = sqlx::query_as(
            "SELECT qs.id, COALESCE(q.assignment_id, 0), qs.user_id, qs.quiz_id,
                    qs.score, qs.workflow_state, qs.finished_at, s.graded_at
               FROM quiz_submissions qs
               LEFT JOIN quizzes q ON q.id = qs.quiz_id
               LEFT JOIN submissions s ON s.id = qs.submission_id
              WHERE qs.id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        Ok(row.map(|r| SubmissionRow {
            id: r.0,
            assignment_id: r.1,
            user_id: r.2,
            group_id: None,
            score: r.4,
            grade: None,
            excused: false,
            workflow_state: r.5.unwrap_or_default(),
            submitted_at: r.6,
            graded_at: r.7.or(r.6),
            finished_at: r.6,
            anonymous_id: String::new(),
            quiz_id: r.3,
        }))
    } else {
        let row: Option<(
            i64,
            i64,
            i64,
            Option<i64>,
            Option<f64>,
            Option<String>,
            Option<bool>,
            Option<String>,
            Option<NaiveDateTime>,
            Option<NaiveDateTime>,
            Option<String>,
        )> = sqlx::query_as(
            "SELECT id, assignment_id, user_id, group_id, score, grade, excused,
                    workflow_state, submitted_at, graded_at, anonymous_id
               FROM submissions WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        Ok(row.map(|r| SubmissionRow {
            id: r.0,
            assignment_id: r.1,
            user_id: r.2,
            group_id: r.3,
            score: r.4,
            grade: r.5,
            excused: r.6.unwrap_or(false),
            workflow_state: r.7.unwrap_or_default(),
            submitted_at: r.8,
            graded_at: r.9,
            finished_at: r.8,
            anonymous_id: r.10.unwrap_or_default(),
            quiz_id: None,
        }))
    }
}

async fn resolve_checkpoint_parent(
    pool: &PgPool,
    asgn: AssignmentRow,
) -> Result<(AssignmentRow, Option<String>), JobError> {
    if let Some(pid) = asgn.parent_assignment_id {
        if let Some(parent) = load_assignment(pool, pid).await? {
            return Ok((parent, asgn.sub_assignment_tag));
        }
    }
    Ok((asgn, None))
}

fn speed_grader_url(ctx: &RenderCtx<'_>, course_id: i64, asgn_id: i64, anon_id: &str) -> String {
    format!(
        "{}/courses/{course_id}/gradebook/speed_grader?anonymous_id={anon_id}&assignment_id={asgn_id}",
        ctx.base_url
    )
}

fn submission_url(ctx: &RenderCtx<'_>, ctx_type: &str, ctx_id: i64, asgn_id: i64, user_id: i64) -> String {
    format!(
        "{}/assignments/{asgn_id}/submissions/{user_id}",
        ctx.context_prefix(ctx_type, ctx_id)
    )
}

fn assignment_url(ctx: &RenderCtx<'_>, ctx_type: &str, ctx_id: i64, asgn_id: i64) -> String {
    format!(
        "{}/assignments/{asgn_id}",
        ctx.context_prefix(ctx_type, ctx_id)
    )
}

fn send_student_names(ctx: &RenderCtx<'_>, sub_user_id: i64) -> bool {
    ctx.user.id != sub_user_id && ctx.user.send_observed_names_in_notifications()
}

fn format_points(points: Option<f64>) -> String {
    match points {
        Some(p) => format_score(p),
        None => "N/A".into(),
    }
}

async fn restrict_quantitative_data(ctx: &RenderCtx<'_>, course_id: i64) -> Result<bool, JobError> {
    let course_flag = ctx.course_flag_enabled(course_id, "restrict_quantitative_data").await?;
    if !course_flag {
        return Ok(false);
    }
    let is_teacher: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments
          WHERE course_id = $1 AND user_id = $2
            AND type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment')
            AND workflow_state IN ('active','invited','creation_pending'))",
    )
    .bind(course_id)
    .bind(ctx.user.id)
    .fetch_one(ctx.pool)
    .await?;
    Ok(!is_teacher)
}

async fn assignment_due_display(ctx: &RenderCtx<'_>, asgn: &AssignmentRow) -> Result<String, JobError> {
    let overrides: Vec<Option<NaiveDateTime>> = sqlx::query_scalar(
        "SELECT due_at FROM assignment_overrides
          WHERE assignment_id = $1 AND workflow_state = 'active'",
    )
    .bind(asgn.id)
    .fetch_all(ctx.pool)
    .await?;

    // Check if user has multiple applicable overrides
    let user_override_dates: Vec<Option<NaiveDateTime>> = sqlx::query_scalar(
        "SELECT DISTINCT ao.due_at
           FROM assignment_overrides ao
           LEFT JOIN assignment_override_students aos ON aos.assignment_override_id = ao.id
           LEFT JOIN enrollments e ON e.course_section_id = ao.set_id AND ao.set_type = 'CourseSection' AND e.user_id = $2 AND e.workflow_state = 'active'
          WHERE ao.assignment_id = $1 AND ao.workflow_state = 'active' AND ao.due_at_overridden = true
            AND (aos.user_id = $2 OR e.id IS NOT NULL)",
    )
    .bind(asgn.id)
    .bind(ctx.user.id)
    .fetch_all(ctx.pool)
    .await?;

    if user_override_dates.len() > 1 {
        return Ok("due: Multiple Dates".into());
    }
    if let Some(Some(dt)) = user_override_dates.first() {
        return Ok(format!("due: {}", ctx.datetime_string(*dt)));
    }
    if let Some(dt) = asgn.due_at {
        return Ok(format!("due: {}", ctx.datetime_string(dt)));
    }
    let is_teacher: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM enrollments
          WHERE course_id = $1 AND user_id = $2
            AND type IN ('TeacherEnrollment','TaEnrollment','DesignerEnrollment')
            AND workflow_state <> 'deleted')",
    )
    .bind(asgn.context_id)
    .bind(ctx.user.id)
    .fetch_one(ctx.pool)
    .await?;
    if is_teacher {
        if overrides.len() > 1 {
            return Ok("due: Multiple Dates".into());
        }
        if let Some(Some(dt)) = overrides.first() {
            return Ok(format!("due: {}", ctx.datetime_string(*dt)));
        }
    }
    Ok("due: No Due Date".into())
}

async fn load_comment_attachments(
    pool: &PgPool,
    attachment_ids_raw: Option<&str>,
) -> Result<Vec<(i64, String, Option<i64>)>, JobError> {
    let Some(raw) = attachment_ids_raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let mut ids = Vec::new();
    for tok in raw.split(|c: char| !c.is_ascii_digit()) {
        if let Ok(id) = tok.parse::<i64>() {
            if id > 0 {
                ids.push(id);
            }
        }
    }
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(i64, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT id, display_name, size FROM attachments WHERE id = ANY($1) AND workflow_state <> 'deleted' ORDER BY id",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, size)| (id, name.unwrap_or_default(), size))
        .collect())
}

pub(super) async fn render(
    slug: &str,
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<Option<RenderedParts>, JobError> {
    match slug {
        "annotation_notification" => Ok(Some(render_annotation_notification(path, ctx).await?)),
        "annotation_teacher_notification" => {
            Ok(Some(render_annotation_teacher_notification(path, ctx).await?))
        }
        "assignment_changed" => Ok(Some(render_assignment_changed(path, ctx).await?)),
        "assignment_created" => Ok(Some(render_assignment_created(path, ctx).await?)),
        "assignment_due_date_changed" => {
            Ok(Some(render_assignment_due_date_changed(path, ctx).await?))
        }
        "assignment_due_date_override_changed" => {
            Ok(Some(render_assignment_due_date_override_changed(path, ctx).await?))
        }
        "assignment_graded" => Ok(Some(render_assignment_graded(path, ctx).await?)),
        "assignment_resubmitted" => Ok(Some(render_submission_event("resubmitted", path, ctx).await?)),
        "assignment_submitted" => Ok(Some(render_submission_event("submitted", path, ctx).await?)),
        "assignment_submitted_late" => {
            Ok(Some(render_submission_event("submitted_late", path, ctx).await?))
        }
        "checkpoints_created" => Ok(Some(render_checkpoints_created(path, ctx).await?)),
        "grade_weight_changed" => Ok(Some(render_grade_weight_changed(path, ctx).await?)),
        "group_assignment_submitted_late" => {
            Ok(Some(render_group_assignment_submitted_late(path, ctx).await?))
        }
        "peer_review_invitation" => Ok(Some(render_peer_review_invitation(path, ctx).await?)),
        "quiz_regrade_finished" => Ok(Some(render_quiz_regrade_finished(path, ctx).await?)),
        "rubric_assessment_submission_reminder" => {
            Ok(Some(render_rubric_assessment_reminder(path, ctx).await?))
        }
        "rubric_association_created" => Ok(Some(render_rubric_association_created(path, ctx).await?)),
        "submission_comment" => Ok(Some(render_submission_comment(path, ctx).await?)),
        "submission_comment_for_teacher" => {
            Ok(Some(render_submission_comment_for_teacher(path, ctx).await?))
        }
        "submission_grade_changed" => Ok(Some(render_submission_grade_changed(path, ctx).await?)),
        "submission_graded" => Ok(Some(render_submission_graded(path, ctx).await?)),
        "submission_needs_grading" => Ok(Some(render_submission_needs_grading(path, ctx).await?)),
        "submission_posted" => Ok(Some(render_submission_posted(path, ctx).await?)),
        "submissions_posted" => Ok(Some(render_submissions_posted(path, ctx).await?)),
        "upcoming_assignment_alert" => Ok(Some(render_upcoming_assignment_alert(path, ctx).await?)),
        _ => Ok(None),
    }
}

async fn render_annotation_notification(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let sub = load_submission_or_quiz_submission(ctx.pool, ctx.asset_class, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("submission not found"))?;
    let asgn = load_assignment(ctx.pool, sub.assignment_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let link = submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id);
    let subject = "A new annotation has been made to your submission document".to_owned();
    let author_name = ctx.data.str("author_name").unwrap_or("");
    let para = if asgn.anonymous_instructor_annotations {
        format!(
            "<p>A new annotation has been made on the assignment {}.</p>",
            asgn.title
        )
    } else {
        format!(
            "<p>A new annotation has been made by {} on the assignment {}.</p>",
            author_name, asgn.title
        )
    };
    let para_html = if asgn.anonymous_instructor_annotations {
        format!(
            "<p>A new annotation has been made on the assignment {}.</p>",
            html_escape(&asgn.title)
        )
    } else {
        format!(
            "<p>A new annotation has been made by {} on the assignment {}.</p>",
            html_escape(author_name),
            html_escape(&asgn.title)
        )
    };
    match path {
        PathKind::Summary => {
            let body = format!("{para}\n\nView Submission\n");
            Ok(ctx.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let text = format!("{para}\n\nView Submission\n");
            let footer = format!("<a href=\"{}\">\n    View Submission\n  </a>", html_escape(&link));
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&para_html), Some(&footer), false))
        }
    }
}

async fn render_annotation_teacher_notification(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let sub = load_submission_or_quiz_submission(ctx.pool, ctx.asset_class, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("submission not found"))?;
    let asgn = load_assignment(ctx.pool, sub.assignment_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let (_, sub_short, _, _) = load_user_name(ctx.pool, sub.user_id).await?;
    let anon = asgn.anonymous_grading;
    let link = if anon {
        speed_grader_url(ctx, asgn.context_id, asgn.id, &sub.anonymous_id)
    } else {
        submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id)
    };
    let subject = if anon {
        format!(
            "Anonymous Submission Annotation: Student ({}), {}, {}",
            sub.anonymous_id, asgn.title, course_name
        )
    } else {
        format!(
            "Submission Annotation: {}, {}, {}",
            sub_short, asgn.title, course_name
        )
    };
    let author_name = ctx.data.str("author_name").unwrap_or("");
    let body_line = if anon {
        format!(
            "Someone just made a new annotation on the anonymous submission for Student ({}) for {}",
            sub.anonymous_id, asgn.title
        )
    } else {
        format!(
            "{} just made a new annotation on the submission for {} for {}",
            author_name, sub_short, asgn.title
        )
    };
    match path {
        PathKind::Summary => Ok(ctx.wrap_plain(subject, Some(link), format!("{body_line}\n"))),
        _ => {
            let text = format!(
                "{body_line}\n\nYou can review the submission details using this link: {link}.\n"
            );
            let html_inner = format!("<p>\n  {}\n</p>", html_escape(&body_line));
            let footer = format!(
                "<a href=\"{}\">\n    Click here to review the submission\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_assignment_changed(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let asgn = load_assignment(ctx.pool, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let link = assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id);
    let subject = format!("Assignment Changed: {}, {}", asgn.title, course_name);
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = ctx.context_host(Some(asgn.root_account_id)).await;
            let body = format!(
                "{}, {} has changed.\n\nMore info at {}\n",
                asgn.title, course_name, host
            );
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => Ok(ctx.wrap_plain(subject, Some(link), String::new())),
        _ => {
            let text = format!(
                "The assignment \"{}\" for {} has changed.  \n\nClick here to view the assignment: \n{}\n",
                asgn.title, course_name, link
            );
            let html_inner = format!(
                "<p>The assignment &quot;{}&quot; for {} has changed.</p>",
                html_escape(&asgn.title),
                html_escape(&course_name)
            );
            let footer = format!(
                "<a href=\"{}\">\n    Click here to view the assignment\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_assignment_created(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let asgn = load_assignment(ctx.pool, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let link = assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id);
    let subject = format!("Assignment Created - {}, {}", asgn.title, course_name);
    let display_text = assignment_due_display(ctx, &asgn).await?;
    match path {
        PathKind::Sms | PathKind::Slack => {
            let body = format!("New assignment for {course_name}\n{display_text}\n");
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => Ok(ctx.wrap_plain(subject, Some(link), format!("{display_text}\n"))),
        _ => {
            let text = format!(
                "A new assignment has been created for your course, {course_name}\n\n{}\n\n{display_text}\nClick here to view the assignment:\n{link}\n",
                asgn.title
            );
            let html_inner = format!(
                "<p>A new assignment has been created for your course, {}</p>\n\n<hr style=\"border: 0;\n    height: 1px;\n    background: #333;\n    background-image: -webkit-linear-gradient(left, #ddd, #aaa, #eee);\n    background-image:    -moz-linear-gradient(left, #ddd, #aaa, #eee);\n    background-image:     -ms-linear-gradient(left, #ddd, #aaa, #eee);\n    background-image:      -o-linear-gradient(left, #ddd, #aaa, #eee);\" />\n\n<p style=\"font-weight: bold;\">{}</p>\n\n<p>\n  {}\n</p>",
                html_escape(&course_name),
                html_escape(&asgn.title),
                html_escape(&display_text)
            );
            let footer = format!(
                "<a href=\"{}\">\n    View the assignment\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_assignment_due_date_changed(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let asgn = load_assignment(ctx.pool, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let link = assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id);
    let subject = format!("Assignment Due Date Changed: {}, {}", asgn.title, course_name);
    let due_str = asgn
        .due_at
        .map(|dt| ctx.datetime_string(dt))
        .unwrap_or_else(|| "No Due Date".into());
    match path {
        PathKind::Sms | PathKind::Slack => {
            let body = if asgn.due_at.is_some() {
                format!("{} is now due:\n{}\n", asgn.title, due_str)
            } else {
                format!("{} is now due: No Due Date\n", asgn.title)
            };
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let body = if asgn.due_at.is_some() {
                format!("due: {due_str}\n")
            } else {
                "due: No Due Date\n".into()
            };
            Ok(ctx.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let text = format!(
                "The due date for the assignment, {}, for the course, {}, has changed to:\n\n  {}\n\n\nClick here to view the assignment: \n{}\n",
                asgn.title, course_name, due_str, link
            );
            let html_inner = format!(
                "<p>The due date for the assignment, {}, for the course, {}, has changed to:</p>\n\n<p>\n  {}\n</p>",
                html_escape(&asgn.title),
                html_escape(&course_name),
                html_escape(&due_str)
            );
            let footer = format!(
                "<a href=\"{}\">\n    View the assignment\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_assignment_due_date_override_changed(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let ov: Option<(Option<i64>, Option<i64>, Option<String>, Option<NaiveDateTime>)> = sqlx::query_as(
        "SELECT COALESCE(ao.assignment_id, q.assignment_id), ao.quiz_id, ao.title, ao.due_at
           FROM assignment_overrides ao
           LEFT JOIN quizzes q ON q.id = ao.quiz_id
          WHERE ao.id = $1",
    )
    .bind(ctx.asset_id)
    .fetch_optional(ctx.pool)
    .await?;
    let (asgn_id, quiz_id, ov_title, ov_due) =
        ov.ok_or_else(|| JobError::new("assignment_override not found"))?;
    let ov_title = ov_title.unwrap_or_default();
    let (item_title, course_name, root_account_id, link) = if let Some(aid) = asgn_id {
        let asgn = load_assignment(ctx.pool, aid)
            .await?
            .ok_or_else(|| JobError::new("assignment not found"))?;
        let cn = ctx.apply_course_name(&asgn.course_name);
        let l = assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id);
        (asgn.title, cn, asgn.root_account_id, l)
    } else if let Some(qid) = quiz_id {
        let q: Option<(Option<String>, String, i64)> = sqlx::query_as(
            "SELECT title, context_type, context_id FROM quizzes WHERE id = $1",
        )
        .bind(qid)
        .fetch_optional(ctx.pool)
        .await?;
        let (qt, ct, cid) = q.ok_or_else(|| JobError::new("quiz not found"))?;
        let ci = load_context(ctx.pool, &ct, cid)
            .await?
            .ok_or_else(|| JobError::new("quiz context not found"))?;
        let cn = ctx.apply_course_name(&ci.name);
        let l = format!("{}/courses/{cid}/quizzes/{qid}", ctx.base_url);
        (qt.unwrap_or_default(), cn, ci.root_account_id, l)
    } else {
        return Err(JobError::new("assignment_override has no assignment"));
    };
    let asgn = AssignmentRow {
        id: asgn_id.unwrap_or(0),
        context_type: "Course".into(),
        context_id: 0,
        title: item_title,
        due_at: ov_due,
        points_possible: None,
        anonymous_grading: false,
        anonymous_instructor_annotations: false,
        anonymous_peer_reviews: false,
        parent_assignment_id: None,
        sub_assignment_tag: None,
        grading_type: String::new(),
        hide_in_gradebook: false,
        course_name: course_name.clone(),
        root_account_id,
    };
    let subject = format!(
        "Assignment Due Date Changed: {}, {} ({})",
        asgn.title, course_name, ov_title
    );
    let due_str = ov_due
        .map(|dt| ctx.datetime_string(dt))
        .unwrap_or_else(|| "No Due Date".into());
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = ctx.context_host(Some(asgn.root_account_id)).await;
            let body = if ov_due.is_some() {
                format!(
                    "{}, {} ({}) is now due\n{}\n\nMore info at {}\n",
                    asgn.title, course_name, ov_title, due_str, host
                )
            } else {
                format!(
                    "{}, {} ({}) no longer has a due date\n\nMore info at {}\n",
                    asgn.title, course_name, ov_title, host
                )
            };
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let body = if ov_due.is_some() {
                format!("due: {due_str}\n")
            } else {
                "due: No Due Date\n".into()
            };
            Ok(ctx.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let text = format!(
                "The due date for the assignment, {}, for the course, {} ({}), has changed to:\n\n  {}\n\n\nClick here to view the assignment: \n{}\n",
                asgn.title, course_name, ov_title, due_str, link
            );
            let html_inner = format!(
                "<p>The due date for the assignment, {}, for the course, {} ({}), has changed to:</p>\n<p>\n  {}\n</p>",
                html_escape(&asgn.title),
                html_escape(&course_name),
                html_escape(&ov_title),
                html_escape(&due_str)
            );
            let footer = format!(
                "<a href=\"{}\">\n    Click here to view the assignment\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_assignment_graded(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let asgn = load_assignment(ctx.pool, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let link = assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id);
    let subject = format!("Assignment Graded: {}, {}", asgn.title, course_name);
    let sentence = format!("The assignment, {}, has been graded.", asgn.title);
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = ctx.context_host(Some(asgn.root_account_id)).await;
            let body = format!(
                "{}, {} has been graded.\n\nMore info at {}\n",
                asgn.title, course_name, host
            );
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => Ok(ctx.wrap_plain(subject, Some(link), format!("{sentence}\n"))),
        _ => {
            let text = format!("{sentence}\n\nYou can view it here:\n{link}\n");
            let html_inner = format!("<p>{}</p>", html_escape(&sentence));
            let footer = format!(
                "<a href=\"{}\">\n    Click here to view the assignment\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_submission_event(
    kind: &str,
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let sub = load_submission_or_quiz_submission(ctx.pool, ctx.asset_class, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("submission not found"))?;
    let asgn = load_assignment(ctx.pool, sub.assignment_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let (user_name, _, _, _) = load_user_name(ctx.pool, sub.user_id).await?;
    let anon = asgn.anonymous_grading;
    let link = if anon {
        speed_grader_url(ctx, asgn.context_id, asgn.id, &sub.anonymous_id)
    } else {
        submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id)
    };
    let host = ctx.context_host(Some(asgn.root_account_id)).await;
    match path {
        PathKind::Sms | PathKind::Slack => {
            let sms_subj = match (kind, anon) {
                ("resubmitted", true) => format!(
                    "A student just turned in their anonymous assignment (again), {}",
                    asgn.title
                ),
                ("resubmitted", false) => format!(
                    "{} just turned in their assignment (again), {}",
                    user_name, asgn.title
                ),
                ("submitted_late", true) => format!(
                    "A student just turned in their anonymous assignment (late), {}",
                    asgn.title
                ),
                ("submitted_late", false) => format!(
                    "{} just turned in their assignment (late), {}",
                    user_name, asgn.title
                ),
                (_, true) => format!(
                    "A student just turned in their anonymous assignment, {}",
                    asgn.title
                ),
                (_, false) => format!(
                    "{} just turned in their assignment, {}",
                    user_name, asgn.title
                ),
            };
            let body = format!("{sms_subj}\n\nMore info at {host}\n");
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let subject = match (kind, anon) {
                ("resubmitted", true) => format!("Anonymous Re-Submission: {}", asgn.title),
                ("resubmitted", false) => format!("Re-Submission: {}, {}", user_name, asgn.title),
                ("submitted_late", true) => format!("Late Anonymous Assignment: {}", asgn.title),
                ("submitted_late", false) => {
                    format!("Late Assignment: {}, {}", user_name, asgn.title)
                }
                (_, true) => format!("Anonymous Submission: {}", asgn.title),
                (_, false) => format!("Submission: {}, {}", user_name, asgn.title),
            };
            let dt = sub
                .submitted_at
                .map(|t| ctx.datetime_string(t))
                .unwrap_or_default();
            let body = format!("turned in: {dt}\n");
            Ok(ctx.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let subject = match (kind, anon) {
                ("resubmitted", true) => format!("Anonymous Re-Submission: {}", asgn.title),
                ("resubmitted", false) => format!("Re-Submission: {}, {}", user_name, asgn.title),
                ("submitted_late", true) => format!(
                    "Late anonymous assignment: A student has submitted late for {}",
                    asgn.title
                ),
                ("submitted_late", false) => format!(
                    "Late assignment: {} has submitted late for {}",
                    user_name, asgn.title
                ),
                (_, true) => format!("Anonymous Submission: {}", asgn.title),
                (_, false) => format!("Submission: {}, {}", user_name, asgn.title),
            };
            let body_line = match (kind, anon) {
                ("resubmitted", true) => format!(
                    "A student has just turned in a re-submission for {} in the course {}",
                    asgn.title, course_name
                ),
                ("resubmitted", false) => format!(
                    "{} has just turned in a re-submission for {} in the course {}",
                    user_name, asgn.title, course_name
                ),
                ("submitted_late", true) => format!(
                    "A student has just turned in a late submission for {} in the course {}",
                    asgn.title, course_name
                ),
                ("submitted_late", false) => format!(
                    "{} has just turned in a late submission for {} in the course {}",
                    user_name, asgn.title, course_name
                ),
                (_, true) => format!(
                    "A student has just turned in a submission for {} in the course {}",
                    asgn.title, course_name
                ),
                (_, false) => format!(
                    "{} has just turned in a submission for {} in the course {}",
                    user_name, asgn.title, course_name
                ),
            };
            let text = format!("{body_line}\n\nYou can view the submission here:\n{link}\n");
            let html_inner = format!("<p>\n  {}\n</p>", html_escape(&body_line));
            let footer = format!(
                "<a href=\"{}\">\n    Click here to view the submission\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_checkpoints_created(
    _path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let sub_asgn = load_assignment(ctx.pool, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("sub_assignment not found"))?;
    let parent_id = sub_asgn.parent_assignment_id.unwrap_or(sub_asgn.id);
    let parent = load_assignment(ctx.pool, parent_id)
        .await?
        .ok_or_else(|| JobError::new("parent assignment not found"))?;
    let course_name = ctx.apply_course_name(&parent.course_name);
    let link = assignment_url(ctx, &parent.context_type, parent.context_id, parent.id);
    let subject = format!("Assignment Created - {}, {}", parent.title, course_name);

    let subs: Vec<(Option<String>, Option<NaiveDateTime>)> = sqlx::query_as(
        "SELECT sub_assignment_tag, due_at FROM assignments
          WHERE parent_assignment_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(parent.id)
    .fetch_all(ctx.pool)
    .await?;

    let topic_due = subs
        .iter()
        .find(|(t, _)| t.as_deref() == Some("reply_to_topic"))
        .and_then(|(_, d)| *d)
        .map(|d| ctx.datetime_string(d))
        .unwrap_or_else(|| "No Due Date".into());
    let entry_due = subs
        .iter()
        .find(|(t, _)| t.as_deref() == Some("reply_to_entry"))
        .and_then(|(_, d)| *d)
        .map(|d| ctx.datetime_string(d))
        .unwrap_or_else(|| "No Due Date".into());
    let req_count: Option<i32> = sqlx::query_scalar(
        "SELECT reply_to_entry_required_count FROM discussion_topics WHERE assignment_id = $1 LIMIT 1",
    )
    .bind(parent.id)
    .fetch_optional(ctx.pool)
    .await?
    .flatten();
    let req_count = req_count.unwrap_or(0);

    let text = format!(
        "A new assignment has been created for your course, {course_name}\n\n{}\n\ndue: reply to topic: {topic_due}\n    additional replies ({req_count}): {entry_due}\n\nClick here to view the assignment:\n{link}\n",
        parent.title
    );
    let html_inner = format!(
        "<p>A new assignment has been created for your course, {}</p>\n\n<hr style=\"border: 0;\n  height: 1px;\n  background: #333;\n  background-image: -webkit-linear-gradient(left, #ddd, #aaa, #eee);\n  background-image:    -moz-linear-gradient(left, #ddd, #aaa, #eee);\n  background-image:     -ms-linear-gradient(left, #ddd, #aaa, #eee);\n  background-image:      -o-linear-gradient(left, #ddd, #aaa, #eee);\" />\n\n<p style=\"font-weight: bold;\">{}</p>\n\n<p>\n  due: reply to topic: {}<br />\n  &nbsp;&nbsp;&nbsp;&nbsp;additional replies ({req_count}): {}\n</p>",
        html_escape(&course_name),
        html_escape(&parent.title),
        html_escape(&topic_due),
        html_escape(&entry_due)
    );
    let footer = format!(
        "<a href=\"{}\">\n    View the assignment\n  </a>",
        html_escape(&link)
    );
    Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
}

async fn render_grade_weight_changed(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let (course_id, asset_name) = if ctx.asset_class == "Course" {
        let cname: Option<String> =
            sqlx::query_scalar("SELECT name FROM courses WHERE id = $1")
                .bind(ctx.asset_id)
                .fetch_optional(ctx.pool)
                .await
                ?
                .flatten();
        (ctx.asset_id, ctx.apply_course_name(&cname.unwrap_or_default()))
    } else {
        let row: Option<(i64, Option<String>)> = sqlx::query_as(
            "SELECT context_id, name FROM assignment_groups WHERE id = $1",
        )
        .bind(ctx.asset_id)
        .fetch_optional(ctx.pool)
        .await?;
        let (cid, gname) = row.ok_or_else(|| JobError::new("assignment_group not found"))?;
        (cid, gname.unwrap_or_default())
    };
    let course: Option<(Option<String>, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT name, group_weighting_scheme, root_account_id FROM courses WHERE id = $1",
    )
    .bind(course_id)
    .fetch_optional(ctx.pool)
    .await?;
    let (raw_cname, scheme, root_aid) = course.ok_or_else(|| JobError::new("course not found"))?;
    let course_name = ctx.apply_course_name(&raw_cname.unwrap_or_default());
    let link = format!("{}/courses/{course_id}/assignments", ctx.base_url);
    let subject = format!("Grade Weight Changed: {asset_name}");
    let is_percent = scheme.as_deref() == Some("percent");
    let groups: Vec<(String, f64)> = if is_percent {
        sqlx::query_as::<_, (Option<String>, Option<f64>)>(
            "SELECT name, group_weight FROM assignment_groups
              WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'available'
              ORDER BY position, id",
        )
        .bind(course_id)
        .fetch_all(ctx.pool)
        .await?
        .into_iter()
        .map(|(n, w)| (n.unwrap_or_default(), w.unwrap_or(0.0)))
        .collect()
    } else {
        Vec::new()
    };

    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = ctx.context_host(root_aid).await;
            let body = format!(
                "The grading policy for the course, {course_name} has changed.\nMore info at {host}\n"
            );
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let mut body = format!("The grading policy for the course, {course_name} has changed.\n\n");
            if is_percent {
                body.push_str("Grading is based on the weighted total for each assignment group:\n");
                for (name, w) in &groups {
                    body.push_str(&format!("- {name}: {}%\n", format_score(*w)));
                }
            } else {
                body.push_str("Grading is based on total points for all assignments.\n");
            }
            Ok(ctx.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let mut text = format!("The grading policy for the course, {course_name} has changed.\n");
            let mut html_inner = format!(
                "<p>The grading policy for the course, {} has changed.</p>\n\n",
                html_escape(&course_name)
            );
            if is_percent {
                text.push_str("Grading is based on the weighted total for each assignment group:\n");
                html_inner.push_str(
                    "<p>\n  Grading is based on the weighted total for each assignment group:",
                );
                for (name, w) in &groups {
                    let ws = format_score(*w);
                    text.push_str(&format!("- {name}: {ws}%\n"));
                    html_inner.push_str(&format!("\n    <br/>- {}: {ws}%", html_escape(name)));
                }
                html_inner.push_str("\n  </p>");
            } else {
                text.push_str("Grading is based on total points for all assignments.\n");
                html_inner.push_str("<p>Grading is based on total points for all assignments.</p>");
            }
            text.push_str(&format!("\nYou can see details here:\n{link}\n"));
            let footer = format!(
                "<a href=\"{}\">\n    You can see details here\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_group_assignment_submitted_late(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let sub = load_submission_or_quiz_submission(ctx.pool, ctx.asset_class, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("submission not found"))?;
    let asgn = load_assignment(ctx.pool, sub.assignment_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let group_name: String = if let Some(gid) = sub.group_id {
        sqlx::query_scalar::<_, Option<String>>("SELECT name FROM groups WHERE id = $1")
            .bind(gid)
            .fetch_optional(ctx.pool)
            .await
            ?
            .flatten()
            .unwrap_or_default()
    } else {
        String::new()
    };
    let link = assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id);
    let subject = format!("Late Assignment: {group_name}, {}", asgn.title);
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = ctx.context_host(Some(asgn.root_account_id)).await;
            let body = format!(
                "{group_name} just turned in their assignment (late), {}\n\nMore info at {host}\n",
                asgn.title
            );
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let body = format!(
                "The group {group_name} turned in a late submission for {} in the course {course_name}.\n",
                asgn.title
            );
            Ok(ctx.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let body_line = format!(
                "The group {group_name} has just turned in a late submission for {} in the course {course_name}.",
                asgn.title
            );
            let text = format!("{body_line}\n\nYou can view the submission here:\n{link}\n");
            let html_inner = format!("<p>{}</p>", html_escape(&body_line));
            let footer = format!(
                "<a href=\"{}\">\n    You can view the submission here\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_peer_review_invitation(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let ar: Option<(i64, String, i64, i64)> = sqlx::query_as(
        "SELECT asset_id, asset_type, user_id, assessor_id FROM assessment_requests WHERE id = $1",
    )
    .bind(ctx.asset_id)
    .fetch_optional(ctx.pool)
    .await?;
    let (sub_id, _asset_type, _user_id, _assessor_id) =
        ar.ok_or_else(|| JobError::new("assessment_request not found"))?;
    let sub = load_submission_or_quiz_submission(ctx.pool, "Submission", sub_id)
        .await?
        .ok_or_else(|| JobError::new("submission not found"))?;
    let asgn = load_assignment(ctx.pool, sub.assignment_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let (reviewee_raw, _, _, _) = load_user_name(ctx.pool, sub.user_id).await?;
    let anon = asgn.anonymous_peer_reviews;
    let reviewee = if anon {
        "Anonymous User".to_owned()
    } else {
        reviewee_raw
    };
    let link = if anon {
        format!(
            "{}/assignments/{}/anonymous_submissions/{}",
            ctx.context_prefix(&asgn.context_type, asgn.context_id),
            asgn.id,
            sub.anonymous_id
        )
    } else {
        submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id)
    };
    let summary_link =
        submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id);
    let subject = format!("Assigned peer review for {reviewee}");
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = ctx.context_host(Some(asgn.root_account_id)).await;
            let body = format!(
                "You've been invited to peer review {reviewee}.\n\nMore info at {host}\n"
            );
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let body = format!(
                "You've been invited to peer review {reviewee}. Follow this link to review them: {summary_link}.\n"
            );
            Ok(ctx.wrap_plain(subject, Some(summary_link), body))
        }
        _ => {
            let text = format!(
                "You've been invited to peer review {reviewee}. Follow this link to review them: {link}.\n"
            );
            let html_inner = format!(
                "You&#39;ve been invited to peer review {}. Follow the link below to review them!",
                html_escape(&reviewee)
            );
            let footer = format!(
                "<a href=\"{}\">\n    Click here to complete your review\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_quiz_regrade_finished(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let row: Option<(i64, Option<String>, Option<String>, String, i64)> = sqlx::query_as(
        "SELECT q.id, q.title, a.title, q.context_type, q.context_id
           FROM quiz_regrades qr
           JOIN quizzes q ON q.id = qr.quiz_id
           LEFT JOIN assignments a ON a.id = q.assignment_id
          WHERE qr.id = $1",
    )
    .bind(ctx.asset_id)
    .fetch_optional(ctx.pool)
    .await?;
    let (quiz_id, quiz_title, asgn_title, ctx_type, ctx_id) =
        row.ok_or_else(|| JobError::new("quiz_regrade not found"))?;
    let quiz_title = quiz_title.unwrap_or_default();
    let quiz_to_s = asgn_title.unwrap_or_else(|| quiz_title.clone());
    let ctx_info = load_context(ctx.pool, &ctx_type, ctx_id)
        .await?
        .ok_or_else(|| JobError::new("quiz context not found"))?;
    let course_name = ctx.apply_course_name(&ctx_info.name);
    let link = format!("{}/courses/{ctx_id}/quizzes/{quiz_id}", ctx.base_url);
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = ctx.context_host(Some(ctx_info.root_account_id)).await;
            let body = format!(
                "Quiz Regrade Finished for {quiz_title} in {course_name}.\n\nMore info at {host}\n"
            );
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let subject = format!("Quiz Regraded: {quiz_title}, {course_name}");
            let body = format!("A regrade has finished for your quiz {quiz_title}.\n");
            Ok(ctx.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let subject = format!("Quiz Regrade Finished: {quiz_title}, {course_name}");
            let text = format!(
                "\nA regrade has finished for the quiz {quiz_to_s}\n\nYou can view the quiz here:\n{link}\n"
            );
            let html_inner = format!(
                "<p></p>\n\n<p>A regrade has finished for the quiz {}</p>",
                html_escape(&quiz_to_s)
            );
            let footer = format!(
                "<a href=\"{}\">\n    You can view the quiz here:\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_rubric_assessment_reminder(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let row: Option<(i64, i64, String, i64)> = sqlx::query_as(
        "SELECT ra.artifact_id, ra.rubric_association_id, rass.context_type, rass.context_id
           FROM rubric_assessments ra
           JOIN rubric_associations rass ON rass.id = ra.rubric_association_id
          WHERE ra.id = $1",
    )
    .bind(ctx.asset_id)
    .fetch_optional(ctx.pool)
    .await?;
    let (sub_id, _rass_id, rass_ctx_type, rass_ctx_id) =
        row.ok_or_else(|| JobError::new("rubric_assessment not found"))?;
    let sub = load_submission_or_quiz_submission(ctx.pool, "Submission", sub_id)
        .await?
        .ok_or_else(|| JobError::new("submission not found"))?;
    let asgn = load_assignment(ctx.pool, sub.assignment_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let rass_ctx = load_context(ctx.pool, &rass_ctx_type, rass_ctx_id)
        .await?
        .ok_or_else(|| JobError::new("rubric_association context not found"))?;
    let ctx_name = ctx.apply_course_name(&rass_ctx.name);
    let link = if asgn.anonymous_peer_reviews {
        format!(
            "{}/assignments/{}/anonymous_submissions/{}",
            ctx.context_prefix(&asgn.context_type, asgn.context_id),
            asgn.id,
            sub.anonymous_id
        )
    } else {
        submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id)
    };
    let subject = format!("Reminder to Assess: {}, {ctx_name}", asgn.title);
    match path {
        PathKind::Sms | PathKind::Slack => {
            let body = format!(
                "You've been reminded to assess {}, {ctx_name}.\n\nMore info at {}\n",
                asgn.title, ctx.host
            );
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let body = format!("You've been reminded to assess: {}, {ctx_name}:\n", asgn.title);
            Ok(ctx.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let text = format!(
                "You've been reminded to assess: {}, {ctx_name}:\n\nYou can review the assessment and submit your entry here:\n{link}\n",
                asgn.title
            );
            let html_inner = format!(
                "<p>You&#39;ve been reminded to assess {}, {}:</p>",
                html_escape(&asgn.title),
                html_escape(&ctx_name)
            );
            let footer = format!(
                "<a href=\"{}\">\n    Click here to review the assessment and submit your entry\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_rubric_association_created(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let row: Option<(i64, String, i64, Option<String>)> = sqlx::query_as(
        "SELECT rubric_id, context_type, context_id, title FROM rubric_associations WHERE id = $1",
    )
    .bind(ctx.asset_id)
    .fetch_optional(ctx.pool)
    .await?;
    let (rubric_id, ctx_type, ctx_id, title) =
        row.ok_or_else(|| JobError::new("rubric_association not found"))?;
    let title = title.unwrap_or_default();
    let ctx_info = load_context(ctx.pool, &ctx_type, ctx_id)
        .await?
        .ok_or_else(|| JobError::new("rubric_association context not found"))?;
    let ctx_name = ctx.apply_course_name(&ctx_info.name);
    let link = format!("{}/rubrics/{rubric_id}", ctx.context_prefix(&ctx_type, ctx_id));
    let subject = format!("New Assessment: {title}, {ctx_name}");
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = ctx.context_host(Some(ctx_info.root_account_id)).await;
            let body = format!(
                "A new assessment has been created for {ctx_name}.\n\nMore info at {host}\n"
            );
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let body = format!("A new assessment has been created for {ctx_name}:\n\n{title}\n");
            Ok(ctx.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let text = format!(
                "A new assessment has been created for {ctx_name}:\n\n{title}\n\nYou can review the assessment and submit your entry here:\n{link}\n"
            );
            let html_inner = format!(
                "<p>A new assessment has been created for {}:</p>\n\n<p><strong>{}</strong></p>",
                html_escape(&ctx_name),
                html_escape(&title)
            );
            let footer = format!(
                "<a href=\"{}\">\n    Click here to review the assessment and submit your entry\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_submission_comment(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let row: Option<(
        i64,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT submission_id, author_id, author_name, comment, media_comment_id, attachment_ids
           FROM submission_comments WHERE id = $1",
    )
    .bind(ctx.asset_id)
    .fetch_optional(ctx.pool)
    .await?;
    let (sub_id, author_id, author_name_col, comment, media_comment_id, att_ids_raw) =
        row.ok_or_else(|| JobError::new("submission_comment not found"))?;
    let comment = comment.unwrap_or_default();
    let has_media = media_comment_id.as_deref().is_some_and(|s| !s.is_empty());
    let sub = load_submission_or_quiz_submission(ctx.pool, "Submission", sub_id)
        .await?
        .ok_or_else(|| JobError::new("submission not found"))?;
    let raw_asgn = load_assignment(ctx.pool, sub.assignment_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let (asgn, _) = resolve_checkpoint_parent(ctx.pool, raw_asgn).await?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let (_, sub_short, _, _) = load_user_name(ctx.pool, sub.user_id).await?;
    let (_, author_short_u, author_avatar, author_email) = match author_id {
        Some(aid) => load_user_name(ctx.pool, aid).await?,
        None => (String::new(), String::new(), None, None),
    };
    let can_read_author = !asgn.anonymous_peer_reviews && !asgn.anonymous_instructor_annotations;
    let author_display = if can_read_author {
        author_name_col
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if author_short_u.is_empty() {
                    "Someone".into()
                } else {
                    author_short_u.clone()
                }
            })
    } else {
        "Anonymous User".into()
    };
    let submittor = if asgn.anonymous_grading && ctx.user.id != sub.user_id {
        "Anonymous User".into()
    } else {
        sub_short
    };
    let a2s = ctx
        .course_flag_enabled(asgn.context_id, "assignments_2_student")
        .await?;
    let link = if a2s {
        assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id)
    } else {
        submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id)
    };
    let summary_link =
        submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id);
    let subject = format!(
        "Submission Comment: {submittor}, {}, {course_name}",
        asgn.title
    );
    let attachments = load_comment_attachments(ctx.pool, att_ids_raw.as_deref()).await?;

    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = ctx.context_host(Some(asgn.root_account_id)).await;
            let body = format!(
                "New comment by {author_display} for {}, {submittor}, {course_name}.\n\nMore info at {host}\n",
                asgn.title
            );
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let body = format!(
                "{author_display} just made a new comment on the submission for {submittor} for {}.\n",
                asgn.title
            );
            Ok(ctx.wrap_plain(subject, Some(summary_link), body))
        }
        _ => {
            let intro = format!(
                "{author_display} just made a new comment on the submission for {submittor} for {}",
                asgn.title
            );
            let mut text = format!("{intro}\n\n{comment}\n\n");
            if has_media {
                text.push_str(&format!(
                    "  This message includes media comments. To listen or reply, click this link: {link}.  When allowed, if you need to include an attachment, please log in to Canvas and reply to the submission.\n"
                ));
            } else {
                text.push_str(&format!(
                    "  You can review the submission details by clicking this link: {link}.\n"
                ));
            }
            if !attachments.is_empty() {
                text.push_str("\n  Attached Files:\n");
                for (aid, name, size) in &attachments {
                    text.push_str(&format!(
                        "    {name} - {}\n    {}/files/{aid}/download\n",
                        readable_size(*size),
                        ctx.base_url
                    ));
                }
            }

            let mut html_inner = format!(
                "<p>{}</p>\n\n{}",
                html_escape(&intro),
                ctx.html_to_simple_html(&comment)
            );
            if can_read_author {
                let short = if author_short_u.is_empty() {
                    author_display.as_str()
                } else {
                    author_short_u.as_str()
                };
                html_inner.push('\n');
                html_inner.push_str(&ctx.author_card_html(
                    short,
                    author_avatar.as_deref(),
                    if ctx.author_email_in_notifications {
                        author_email.as_deref()
                    } else {
                        None
                    },
                    true,
                    None,
                    false,
                ));
            }
            if has_media {
                html_inner.push_str(
                    "\n<p>This message includes media comments. To listen or reply, click the link below:</p>",
                );
            } else if ctx.reply_to_enabled {
                html_inner.push_str(
                    "\n<p>You can review the submission details using the link below, or can reply to this comment by responding to this message.  When allowed, if you need to include an attachment, please log in to Canvas and reply to the submission.</p>",
                );
            } else {
                html_inner.push_str("\n<p>You can review the submission details using the link below.</p>");
            }
            if !attachments.is_empty() {
                html_inner.push_str("\n<div style=\"margin-top: 20px; padding: 10px; border: 1px solid #f1f1f1; background-color: #f3f3f3;\">\n  <p style=\"margin: 0px;\">Attached Files:</p>\n  <ul style=\"padding-left: 20px;\">");
                for (aid, name, size) in &attachments {
                    let dl = format!("{}/files/{aid}/download", ctx.base_url);
                    html_inner.push_str(&format!(
                        "\n    <li><a href=\"{}\">{} - {}</a></li>",
                        html_escape(&dl),
                        html_escape(name),
                        html_escape(&readable_size(*size))
                    ));
                }
                html_inner.push_str("\n  </ul>\n</div>");
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click here to view the comment\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_submission_comment_for_teacher(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let row: Option<(
        i64,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT submission_id, author_id, author_name, comment, media_comment_id, attachment_ids
           FROM submission_comments WHERE id = $1",
    )
    .bind(ctx.asset_id)
    .fetch_optional(ctx.pool)
    .await?;
    let (sub_id, author_id, author_name_col, comment, media_comment_id, att_ids_raw) =
        row.ok_or_else(|| JobError::new("submission_comment not found"))?;
    let comment = comment.unwrap_or_default();
    let has_media = media_comment_id.as_deref().is_some_and(|s| !s.is_empty());
    let sub = load_submission_or_quiz_submission(ctx.pool, "Submission", sub_id)
        .await?
        .ok_or_else(|| JobError::new("submission not found"))?;
    let asgn = load_assignment(ctx.pool, sub.assignment_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let (_, sub_short, _, _) = load_user_name(ctx.pool, sub.user_id).await?;
    let (author_full, author_short_u, author_avatar, author_email) = match author_id {
        Some(aid) => load_user_name(ctx.pool, aid).await?,
        None => (String::new(), String::new(), None, None),
    };
    let author_name = author_name_col
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| author_full.clone());
    let anon = asgn.anonymous_grading;
    let anon_author_id: Option<String> = if anon {
        if author_id == Some(sub.user_id) {
            Some(sub.anonymous_id.clone()).filter(|s| !s.is_empty())
        } else if let Some(aid) = author_id {
            sqlx::query_scalar::<_, Option<String>>(
                "SELECT anonymous_id FROM submissions WHERE assignment_id = $1 AND user_id = $2 LIMIT 1",
            )
            .bind(asgn.id)
            .bind(aid)
            .fetch_optional(ctx.pool)
            .await
            ?
            .flatten()
            .filter(|s| !s.is_empty())
        } else {
            None
        }
    } else {
        None
    };

    let link = if anon {
        speed_grader_url(ctx, asgn.context_id, asgn.id, &sub.anonymous_id)
    } else {
        submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id)
    };
    let attachments = load_comment_attachments(ctx.pool, att_ids_raw.as_deref()).await?;

    match path {
        PathKind::Sms | PathKind::Slack => {
            let sms_subj = if anon {
                if let Some(ref aa) = anon_author_id {
                    format!(
                        "New anonymous comment by Student ({aa}) for {}, Student ({}), {course_name}.",
                        asgn.title, sub.anonymous_id
                    )
                } else {
                    format!(
                        "New anonymous comment for {}, Student ({}), {course_name}.",
                        asgn.title, sub.anonymous_id
                    )
                }
            } else {
                format!(
                    "New comment by {author_full} for {}, {sub_short}, {course_name}.",
                    asgn.title
                )
            };
            let host = ctx.context_host(Some(asgn.root_account_id)).await;
            let body = format!("{sms_subj}\n\nMore info at {host}\n");
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let subject = if anon {
                format!(
                    "Anonymous Submission Comment: Student ({}), {}, {course_name}",
                    sub.anonymous_id, asgn.title
                )
            } else {
                format!("Submission Comment: {sub_short}, {}, {course_name}", asgn.title)
            };
            let body_line = if anon {
                if let Some(ref aa) = anon_author_id {
                    format!(
                        "Student ({aa}) just made a new comment on the anonymous submission for Student ({}) for {}",
                        sub.anonymous_id, asgn.title
                    )
                } else {
                    format!(
                        "Someone just made a new comment on the anonymous submission for Student ({}) for {}.",
                        sub.anonymous_id, asgn.title
                    )
                }
            } else {
                format!(
                    "{author_name} just made a new comment on the submission for {sub_short} for {}.",
                    asgn.title
                )
            };
            Ok(ctx.wrap_plain(subject, Some(link), format!("{body_line}\n")))
        }
        _ => {
            let subject = if anon {
                format!(
                    "Anonymous Submission Comment: Student ({}), {}, {course_name}",
                    sub.anonymous_id, asgn.title
                )
            } else {
                format!("Submission Comment: {sub_short}, {}, {course_name}", asgn.title)
            };
            let body_line = if anon {
                if let Some(ref aa) = anon_author_id {
                    format!(
                        "Student ({aa}) just made a new comment on the anonymous submission for Student ({}) for {}",
                        sub.anonymous_id, asgn.title
                    )
                } else {
                    format!(
                        "Someone just made a new comment on the anonymous submission for Student ({}) for {}",
                        sub.anonymous_id, asgn.title
                    )
                }
            } else {
                format!(
                    "{author_name} just made a new comment on the submission for {sub_short} for {}",
                    asgn.title
                )
            };
            let can_reply = !anon && ctx.reply_to_enabled;
            let mut text = format!("{body_line}\n\n{comment}\n\n");
            if has_media {
                text.push_str(&format!(
                    "  This message includes media comments. To listen or reply, click this link: {link}.\n"
                ));
            } else if can_reply {
                text.push_str(&format!(
                    "  You can reply to this comment by responding to this message, or review the submission details using this link: {link}.  When allowed, if you need to include an attachment, please log in to Canvas and reply to the submission\n"
                ));
            } else {
                text.push_str(&format!(
                    "  You can review the submission details using this link: {link}.\n"
                ));
            }
            if !attachments.is_empty() {
                text.push_str("\n  Attached Files:\n");
                for (aid, name, size) in &attachments {
                    text.push_str(&format!(
                        "    {name} - {}\n    {}/files/{aid}/download\n",
                        readable_size(*size),
                        ctx.base_url
                    ));
                }
            }

            let mut html_inner = format!(
                "<p>\n  {}\n</p>\n\n{}",
                html_escape(&body_line),
                ctx.format_message(&comment)
            );
            if !anon {
                let short = if author_short_u.is_empty() {
                    author_name.as_str()
                } else {
                    author_short_u.as_str()
                };
                html_inner.push('\n');
                html_inner.push_str(&ctx.author_card_html(
                    short,
                    author_avatar.as_deref(),
                    if ctx.author_email_in_notifications {
                        author_email.as_deref()
                    } else {
                        None
                    },
                    true,
                    None,
                    false,
                ));
            }
            if has_media {
                html_inner.push_str(
                    "\n<p>This message includes media comments. To listen or reply, click the link below:</p>",
                );
            } else {
                html_inner.push_str(
                    "\n<p>You can review the submission details by clicking the link below:</p>",
                );
            }
            if !attachments.is_empty() {
                html_inner.push_str("\n<div style=\"margin-top: 20px; padding: 10px; border: 1px solid #f1f1f1; background-color: #f3f3f3;\">\n  <p style=\"margin: 0px;\">Attached Files:</p>\n  <ul style=\"padding-left: 20px;\">");
                for (aid, name, size) in &attachments {
                    let dl = format!("{}/files/{aid}/download", ctx.base_url);
                    html_inner.push_str(&format!(
                        "\n    <li><a href=\"{}\">{} - {}</a></li>",
                        html_escape(&dl),
                        html_escape(name),
                        html_escape(&readable_size(*size))
                    ));
                }
                html_inner.push_str("\n  </ul>\n</div>");
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click here to review the submission\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_submission_grade_changed(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let sub = load_submission_or_quiz_submission(ctx.pool, ctx.asset_class, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("submission not found"))?;
    let raw_asgn = load_assignment(ctx.pool, sub.assignment_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let (asgn, _) = resolve_checkpoint_parent(ctx.pool, raw_asgn).await?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let (sub_user_name, _, _, _) = load_user_name(ctx.pool, sub.user_id).await?;
    let a2s = ctx
        .course_flag_enabled(asgn.context_id, "assignments_2_student")
        .await?;
    let link = if a2s {
        assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id)
    } else {
        submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id)
    };
    let summary_link =
        submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id);
    let subject = format!("Grade Changed: {}, {course_name}", asgn.title);
    let graded_date = sub
        .graded_at
        .map(|t| ctx.datetime_string(t))
        .unwrap_or_else(|| "No Date Set".into());
    let show_names = send_student_names(ctx, sub.user_id);
    let send_scores = ctx.user.send_scores_in_emails(ctx.allow_scores_in_emails);
    let rqd = restrict_quantitative_data(ctx, asgn.context_id).await?;
    let pending = sub.workflow_state == "pending_review";

    let score_line = if send_scores {
        if sub.excused {
            Some("This assignment has been excused.".to_owned())
        } else if let Some(sc) = sub.score {
            if rqd {
                Some(format!("grade: {}", sub.grade.as_deref().unwrap_or("")))
            } else {
                Some(format!(
                    "score: {} out of {}",
                    format_score(sc),
                    format_points(asgn.points_possible)
                ))
            }
        } else {
            None
        }
    } else {
        None
    };

    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = ctx.context_host(Some(asgn.root_account_id)).await;
            let mut body = if show_names {
                format!(
                    "The grade for {} in {course_name} for {sub_user_name} just changed.\n\n",
                    asgn.title
                )
            } else {
                format!("Your grade for {} in {course_name} just changed.\n\n", asgn.title)
            };
            body.push_str(&format!("re-graded: {graded_date}\n"));
            if sub.score.is_some() && send_scores {
                if let Some(ref s) = score_line {
                    body.push_str(&format!("  {s}\n"));
                }
            }
            if pending {
                body.push_str("score pending review by the teacher\n");
            }
            body.push_str(&format!("\nMore info at {host}\n"));
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let mut body = String::new();
            if show_names {
                body.push_str(&format!("  For {sub_user_name}\n"));
            }
            body.push_str(&format!("re-graded: {graded_date}\n"));
            if sub.score.is_some() && send_scores {
                if let Some(ref s) = score_line {
                    body.push_str(&format!("  {s}\n"));
                }
            }
            if pending {
                body.push_str("score pending review by the teacher\n");
            }
            Ok(ctx.wrap_plain(subject, Some(summary_link), body))
        }
        _ => {
            let intro = if show_names {
                format!(
                    "The grade on assignment {} has been changed for {sub_user_name}.",
                    asgn.title
                )
            } else {
                format!("The grade on your assignment {} has been changed.", asgn.title)
            };
            let mut text = format!("{intro}\n\nre-graded: {graded_date}\n");
            if let Some(ref s) = score_line {
                text.push_str(&format!("  {s}\n"));
            }
            if pending {
                text.push_str("\nscore pending review by the teacher\n");
            }
            text.push_str(&format!("\nYou can review the assignment here:\n{link}\n"));

            let mut html_inner = format!(
                "<p>{}</p>\n\n<p>re-graded: {}</p>",
                html_escape(&intro),
                html_escape(&graded_date)
            );
            if let Some(ref s) = score_line {
                html_inner.push_str(&format!("\n\n<p>{}</p>", html_escape(s)));
            }
            html_inner.push_str(&format!(
                "\n\n<p>{}</p>",
                if pending {
                    "score pending review by the teacher"
                } else {
                    ""
                }
            ));
            let footer = format!(
                "<a href=\"{}\">\n    You can review the assignment here\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_submission_graded(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let sub = load_submission_or_quiz_submission(ctx.pool, ctx.asset_class, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("submission not found"))?;
    let raw_asgn = load_assignment(ctx.pool, sub.assignment_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let (asgn, cp_tag) = resolve_checkpoint_parent(ctx.pool, raw_asgn).await?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let (sub_user_name, _, _, _) = load_user_name(ctx.pool, sub.user_id).await?;
    let a2s = ctx
        .course_flag_enabled(asgn.context_id, "assignments_2_student")
        .await?;
    let link = if a2s {
        assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id)
    } else {
        submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id)
    };
    let summary_link = assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id);
    let subject = format!("Assignment Graded: {}, {course_name}", asgn.title);
    let tag_label = match cp_tag.as_deref() {
        Some("reply_to_topic") => "Reply To Topic",
        Some("reply_to_entry") => "Reply To Entry",
        _ => "",
    };
    let assignment_title = format!("{} {tag_label}", asgn.title).trim().to_owned();
    let graded_date = sub
        .graded_at
        .map(|t| ctx.datetime_string(t))
        .unwrap_or_else(|| "No Date Set".into());
    let show_names = send_student_names(ctx, sub.user_id);
    let send_scores = ctx.user.send_scores_in_emails(ctx.allow_scores_in_emails);
    let rqd = restrict_quantitative_data(ctx, asgn.context_id).await?;
    let pending = sub.workflow_state == "pending_review";

    let score_line = if send_scores {
        if sub.excused {
            Some("This assignment has been excused.".to_owned())
        } else if let Some(sc) = sub.score {
            if rqd {
                Some(format!("grade: {}", sub.grade.as_deref().unwrap_or("")))
            } else {
                Some(format!(
                    "score: {} out of {}",
                    format_score(sc),
                    format_points(asgn.points_possible)
                ))
            }
        } else {
            None
        }
    } else {
        None
    };

    match path {
        PathKind::Sms | PathKind::Slack => {
            let mut body = if show_names {
                format!("{assignment_title} has been graded for {sub_user_name}.\n")
            } else {
                format!("{assignment_title} has been graded.\n")
            };
            if sub.score.is_some() && send_scores {
                if let Some(ref s) = score_line {
                    body.push_str(&format!("  {s}\n"));
                }
            }
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let mut body = String::new();
            if show_names {
                body.push_str(&format!("  For {sub_user_name}\n"));
            }
            body.push_str(&format!("graded: {graded_date}\n"));
            if sub.score.is_some() && send_scores {
                if let Some(ref s) = score_line {
                    body.push_str(&format!("  {s}\n"));
                }
            }
            if pending {
                body.push_str("score pending review by the teacher\n");
            }
            Ok(ctx.wrap_plain(subject, Some(summary_link), body))
        }
        _ => {
            let intro = if show_names {
                format!("{assignment_title} has been graded for {sub_user_name}.")
            } else {
                format!("Your assignment {assignment_title} has been graded.")
            };
            let mut text = format!("{intro}\n\ngraded: {graded_date}\n");
            if let Some(ref s) = score_line {
                text.push_str(&format!("{s}\n"));
            }
            if pending {
                text.push_str("score pending review by the teacher\n");
            }
            text.push_str(&format!("\nYou can review the assignment here:\n{link}\n"));

            let mut html_inner = format!(
                "{}\n\n<p>graded: {}</p>",
                html_escape(&intro),
                html_escape(&graded_date)
            );
            if let Some(ref s) = score_line {
                html_inner.push_str(&format!("\n\n<p>{}</p>", html_escape(s)));
            }
            html_inner.push_str(&format!(
                "\n\n<p>{}</p>",
                if pending {
                    "score pending review by the teacher"
                } else {
                    ""
                }
            ));
            let footer = format!(
                "<a href=\"{}\">\n    You can review the assignment here\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_submission_needs_grading(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let sub = load_submission_or_quiz_submission(ctx.pool, ctx.asset_class, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("quiz_submission not found"))?;
    let quiz_id = sub
        .quiz_id
        .ok_or_else(|| JobError::new("quiz_id missing on submission"))?;
    let qrow: Option<(Option<String>, String, i64)> =
        sqlx::query_as("SELECT title, context_type, context_id FROM quizzes WHERE id = $1")
            .bind(quiz_id)
            .fetch_optional(ctx.pool)
            .await
            ?;
    let (qtitle, qctx_type, qctx_id) = qrow.ok_or_else(|| JobError::new("quiz not found"))?;
    let quiz_title = qtitle.unwrap_or_default();
    let raw_asgn = if sub.assignment_id > 0 {
        load_assignment(ctx.pool, sub.assignment_id).await?
    } else {
        None
    };
    let (asgn_title, course_name, root_aid, points_possible) = match raw_asgn {
        Some(a) => {
            let (p, _) = resolve_checkpoint_parent(ctx.pool, a).await?;
            let cn = ctx.apply_course_name(&p.course_name);
            (p.title, cn, p.root_account_id, p.points_possible)
        }
        None => {
            let ci = load_context(ctx.pool, &qctx_type, qctx_id)
                .await
                ?;
            let cn = ctx.apply_course_name(ci.as_ref().map(|c| c.name.as_str()).unwrap_or(""));
            (
                quiz_title.clone(),
                cn,
                ci.map(|c| c.root_account_id).unwrap_or(0),
                None,
            )
        }
    };
    let (user_name, _, _, _) = load_user_name(ctx.pool, sub.user_id).await?;
    let link = format!(
        "{}/courses/{qctx_id}/quizzes/{quiz_id}/history?quiz_submission_id={}",
        ctx.base_url, sub.id
    );
    let submitted_date = sub
        .finished_at
        .map(|t| ctx.datetime_string(t))
        .unwrap_or_default();
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = ctx.context_host(Some(root_aid)).await;
            let graded_date = sub
                .graded_at
                .map(|t| ctx.datetime_string(t))
                .unwrap_or_else(|| "No Date Set".into());
            let mut body = format!(
                "Your grade for {asgn_title}, {course_name} just changed.\n\nre-graded: {graded_date}\n"
            );
            if let Some(sc) = sub.score {
                if ctx.user.send_scores_in_emails(ctx.allow_scores_in_emails) {
                    body.push_str(&format!(
                        "  score:  {} out of {}\n",
                        format_score(sc),
                        format_points(points_possible)
                    ));
                }
            }
            if sub.workflow_state == "pending_review" {
                body.push_str("score pending review by the teacher\n");
            }
            body.push_str(&format!("\nMore info at {host}\n"));
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let subject = format!("Quiz Submitted: {asgn_title}, {course_name}");
            let body = format!(
                "A submission has been turned in for your quiz, <b><a href=\"{link}\">{quiz_title}</a></b>, and it requires manual grading.\n\nsubmitted: {submitted_date}\n"
            );
            Ok(ctx.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let subject = format!("Quiz Submitted: {quiz_title}, {course_name}");
            let text = format!(
                "{user_name} has completed the quiz {quiz_title}, and it requires manual grading.\n\nsubmitted: {submitted_date}\n\nYou can review the submission here:\n{link}\n"
            );
            let html_inner = format!(
                "<p>{} has completed the quiz {}, and it requires manual grading.</p>\n\n<p>submitted: {}</p>",
                html_escape(&user_name),
                html_escape(&quiz_title),
                html_escape(&submitted_date)
            );
            let footer = format!(
                "<a href=\"{}\">\n    You can review the submission here\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_submission_posted(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let sub = load_submission_or_quiz_submission(ctx.pool, ctx.asset_class, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("submission not found"))?;
    let raw_asgn = load_assignment(ctx.pool, sub.assignment_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let (asgn, _) = resolve_checkpoint_parent(ctx.pool, raw_asgn).await?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let link = submission_url(ctx, &asgn.context_type, asgn.context_id, asgn.id, sub.user_id);
    let graded_date = sub.graded_at.map(|t| ctx.datetime_string(t));
    let send_scores = ctx.user.send_scores_in_emails(ctx.allow_scores_in_emails);
    let rqd = restrict_quantitative_data(ctx, asgn.context_id).await?;
    let pending = sub.workflow_state == "pending_review";

    let score_line = if send_scores {
        if sub.excused {
            Some("This assignment has been excused.".to_owned())
        } else if let Some(sc) = sub.score {
            if rqd {
                Some(format!("grade: {}", sub.grade.as_deref().unwrap_or("")))
            } else {
                Some(format!(
                    "score: {} out of {}",
                    format_score(sc),
                    format_points(asgn.points_possible)
                ))
            }
        } else {
            None
        }
    } else {
        None
    };

    match path {
        PathKind::Sms | PathKind::Slack => {
            let mut body = format!(
                "Your instructor has released grade changes and new comments for {}, {course_name}.\n",
                asgn.title
            );
            if let Some(ref gd) = graded_date {
                body.push_str(&format!("\n  graded: {gd}\n"));
            }
            if sub.score.is_some() && send_scores {
                if let Some(ref s) = score_line {
                    body.push_str(&format!("\n  {s}\n"));
                }
            }
            body.push_str(&format!("\nMore info at {link}.\n"));
            Ok(ctx.wrap_plain("Canvas Alert".into(), Some(link), body))
        }
        PathKind::Summary => {
            let subject = format!(
                "Grade changes and new comments released for: {}, {course_name}",
                asgn.title
            );
            let mut body = String::new();
            if let Some(ref gd) = graded_date {
                body.push_str(&format!("  graded: {gd}\n"));
            }
            if sub.score.is_some() && send_scores {
                if let Some(ref s) = score_line {
                    body.push_str(&format!("  {s}\n"));
                }
            }
            if pending {
                body.push_str("score pending review by the teacher\n");
            }
            Ok(ctx.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let subject = format!("Submission Posted: {}, {course_name}", asgn.title);
            let intro = format!(
                "Your instructor has released grade changes and new comments for {}. These changes are now viewable.",
                asgn.title
            );
            let mut text = format!("{intro}\n");
            if let Some(ref gd) = graded_date {
                text.push_str(&format!("  graded: {gd}\n"));
            }
            if let Some(ref s) = score_line {
                text.push_str(&format!("\n    {s}\n"));
            }
            if pending {
                text.push_str("score pending review by the teacher\n");
            }
            text.push_str(&format!("\nYou can view it here: {link}.\n"));

            let mut html_inner = format!("<p>{}</p>", html_escape(&intro));
            if let Some(ref gd) = graded_date {
                html_inner.push_str(&format!("\n\n  <p>graded: {}</p>", html_escape(gd)));
            }
            if let Some(ref s) = score_line {
                html_inner.push_str(&format!("\n\n    <p>{}</p>", html_escape(s)));
            }
            html_inner.push_str(&format!(
                "\n\n<p>{}</p>",
                if pending {
                    "score pending review by the teacher"
                } else {
                    ""
                }
            ));
            let footer = format!(
                "<a href=\"{}\">\n    You can view it here\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_submissions_posted(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let asgn = load_assignment(ctx.pool, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let link = assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id);
    let graded_only = ctx.data.bool("graded_only");
    let section_names = ctx.data.strings("section_names");
    let body_text = match (graded_only, section_names.is_empty()) {
        (true, false) => format!(
            "Grade changes and comments have been released for everyone graded in sections: {}.",
            mail::to_sentence(&section_names)
        ),
        (true, true) => {
            "Grade changes and comments have been released for everyone graded.".to_owned()
        }
        (false, false) => format!(
            "Grade changes and comments have been released for everyone in sections: {}.",
            mail::to_sentence(&section_names)
        ),
        (false, true) => "Grade changes and comments have been released for everyone.".to_owned(),
    };
    match path {
        PathKind::Sms | PathKind::Slack => {
            let body = format!("{body_text}\n\nMore info at {link}\n");
            Ok(ctx.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => Ok(ctx.wrap_plain(body_text, Some(link), String::new())),
        _ => {
            let subject = format!("Submissions Posted: {}, {course_name}", asgn.title);
            let text = format!("{body_text}\n\nYou can view the assignment here:\n{link}\n");
            let html_inner = format!("<p>{}</p>", html_escape(&body_text));
            let footer = format!(
                "<a href=\"{}\">\n    You can view the assignment here\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}

async fn render_upcoming_assignment_alert(
    path: PathKind,
    ctx: &RenderCtx<'_>,
) -> Result<RenderedParts, JobError> {
    let asgn = load_assignment(ctx.pool, ctx.asset_id)
        .await?
        .ok_or_else(|| JobError::new("assignment not found"))?;
    let course_name = ctx.apply_course_name(&asgn.course_name);
    let link = assignment_url(ctx, &asgn.context_type, asgn.context_id, asgn.id);
    let subject = format!("Upcoming Due Date - {}, {course_name}", asgn.title);
    let due_dt = ctx.data.time("assignment_due_date").or(asgn.due_at);
    let due_str = due_dt
        .map(|t| ctx.datetime_string(t))
        .unwrap_or_default();
    let text = format!(
        "Your assignment {} is due on {due_str}. Click the following link to visit your assignment and get it in on time:\n{link}\n",
        asgn.title
    );
    match path {
        PathKind::Sms | PathKind::Slack => Ok(ctx.wrap_plain("Canvas Alert".into(), Some(link), text)),
        PathKind::Summary => Ok(ctx.wrap_plain(subject, Some(link), text)),
        _ => {
            let html_inner = format!(
                "<p>Your assignment {} is due on {}.</p>\n<p>\n  <a href=\"{}\">\n    Click here to visit your assignment and get it in on time!\n  </a>\n</p>",
                html_escape(&asgn.title),
                html_escape(&due_str),
                html_escape(&link)
            );
            let footer = format!(
                "<a href=\"{}\">\n    View the assignment\n  </a>",
                html_escape(&link)
            );
            Ok(ctx.wrap_email(subject, Some(link), &text, Some(&html_inner), Some(&footer), false))
        }
    }
}
