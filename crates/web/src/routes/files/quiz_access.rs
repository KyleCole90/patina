//! File permissions obtained from an assessment question, quiz or attempt.
//! Use the quizzes controller's course permissions and visibility calculation.

use canvas_db::files_store::{self as fdb, AttachmentRow};
use canvas_db::quizzes_store::{self as qdb, QuizSubmissionRow};
use canvas_policy::ids::UserId;

use super::FilePerm;
use crate::api::{Fallback, raised};
use crate::routes::quizzes::common as quizzes;

pub(super) async fn grants(
    perm: &FilePerm<'_>,
    id: i64,
    user: Option<UserId>,
    attempt: Option<&QuizSubmissionRow>,
    right: &str,
) -> Result<bool, Fallback> {
    let pool = perm.env.pool;
    let Some(quiz) = qdb::find_quiz_by_id(pool, id).await? else {
        return Ok(false);
    };
    if quiz.context_type != "Course" {
        return Ok(false);
    }
    let Some(course) = canvas_db::serializer_rows::courses(pool, &[quiz.context_id])
        .await?
        .into_iter()
        .next()
    else {
        return Ok(false);
    };
    let viewer = user.map(|u| u.0);
    let mut policy = quizzes::load_course_perm(perm.call, course.id, viewer.as_slice()).await?;
    let mut cp = quizzes::eval_course_perms(&mut policy, &course, viewer).await?;
    quizzes::load_observer_context(pool, course.id, viewer, &mut cp).await?;
    let overrides =
        qdb::active_overrides_for_quizzes(pool, &[id], quiz.assignment_id.as_slice()).await?;
    let ids: Vec<_> = overrides.iter().map(|o| o.id).collect();
    let students = qdb::override_student_ids(pool, &ids).await?;
    let sections = match viewer {
        Some(uid) => qdb::user_student_section_ids(pool, course.id, uid).await?,
        None => Vec::new(),
    };
    let refs: Vec<_> = overrides.iter().collect();
    let visible =
        quizzes::quiz_visible_to_user(pool, &quiz, &cp, viewer, &refs, &students, &sections)
            .await?;
    let has_periods = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = quizzes::eval_quiz_rights(
        pool,
        &course,
        &quiz,
        &cp,
        viewer,
        visible,
        has_periods,
        perm.now,
    )
    .await?;
    match attempt {
        Some(qs) => {
            quizzes::quiz_submission_grants_right(
                pool, &course, &quiz, qs, &rights, &cp, viewer, perm.now, false, right,
            )
            .await
        }
        None => Ok(match right {
            "read" => rights.read,
            "grade" => rights.grade,
            _ => false,
        }),
    }
}

/// AssessmentQuestion#set_policy delegates to the question bank context.
/// An active student can also read through a quiz using the question, but
/// only on the branch of Attachment#set_policy which checks locks.
pub(super) async fn question(
    perm: &mut FilePerm<'_>,
    id: i64,
    user: Option<UserId>,
    through_quiz: bool,
) -> Result<bool, Fallback> {
    let pool = perm.env.pool;
    let Some((Some(kind), Some(cid), in_quiz)) = fdb::assessment_question_context(pool, id).await?
    else {
        return Ok(false);
    };
    for right in [
        "manage_assignments_edit",
        "manage_assignments_add",
        "manage_assignments_delete",
    ] {
        if super::verifier::context_right(perm, &kind.to_lowercase(), cid, user, right).await? {
            return Ok(true);
        }
    }
    if through_quiz
        && in_quiz
        && let Some(uid) = user
    {
        for quiz in fdb::assessment_question_quizzes(pool, id, uid.0).await? {
            if grants(perm, quiz, user, None, "read").await? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Quiz attempts have an embedded copy of the questions. Rails checks the
/// attempt's quiz_data even for questions which have subsequently changed.
pub(super) async fn attempt(
    perm: &mut FilePerm<'_>,
    att: &AttachmentRow,
    id: i64,
    user: Option<UserId>,
    location: bool,
) -> Result<bool, Fallback> {
    let pool = perm.env.pool;
    let Some(qs) = qdb::find_quiz_submission(pool, None, id, false).await? else {
        return Ok(false);
    };
    if location {
        let Some(data) = qs.quiz_data.as_deref().map(raised::yaml).transpose()? else {
            return Ok(false);
        };
        let Some(questions) = data.as_array().filter(|v| !v.is_empty()) else {
            return Ok(false);
        };
        let matches = match att.context_type.as_deref() {
            Some("Quizzes::QuizSubmission") => att.context_id == Some(id),
            Some("AssessmentQuestion") => questions.iter().any(|q| {
                q.get("assessment_question_id").and_then(|v| v.as_i64()) == att.context_id
            }),
            _ => false,
        };
        if !matches
            && fdb::attachment_association_root(pool, att.id, "Quizzes::QuizSubmission", id, None)
                .await?
                .is_none()
        {
            return Ok(false);
        }
        let Some(quiz) = qdb::find_quiz_by_id(pool, qs.quiz_id).await? else {
            return Ok(false);
        };
        let Some(root) = quiz.root_account_id else {
            return Ok(false);
        };
        if user.is_none()
            || !perm
                .ask(|p| {
                    p.feature_enabled(
                        canvas_policy::ids::AccountId(root),
                        "file_association_access",
                    )
                })
                .await?
        {
            return Ok(false);
        }
    }
    grants(perm, qs.quiz_id, user, Some(&qs), "read").await
}
