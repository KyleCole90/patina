//! SubmissionGrader#track_outcomes, including the inline test-mode
//! QuizOutcomeResultBuilder and production's delayed update_outcomes.
use canvas_core::yaml::Value as Y;
use canvas_db::{
    PgPool,
    feature_flags::ContextRef,
    quizzes_store::{
        self as db, QuizAlignment, QuizOutcomeAttempt, QuizOutcomeScore, QuizRow, QuizSubmissionRow,
    },
    serializer_rows::Course,
};
use chrono::NaiveDateTime;

use super::common::flag_enabled;
use super::score_updates::yaml_f64;
use crate::{
    api::Fallback,
    ctx::Ctx,
    routes::{inbox::serialize::truncate_text, speedgrader as sg},
};

struct ResultSet {
    key: QuizAlignment,
    grade: QuizOutcomeScore,
    questions: Vec<(i64, QuizOutcomeScore)>,
}

pub(super) struct Outcomes {
    row: QuizOutcomeAttempt,
    delayed: Vec<i64>,
    grades: Vec<ResultSet>,
    rollup: bool,
}

impl Outcomes {
    #[allow(clippy::too_many_arguments)]
    pub async fn plan(
        ctx: &Ctx,
        course: &Course,
        quiz: &QuizRow,
        qs: &QuizSubmissionRow,
        questions: &Y,
        answers: &Y,
        attempt: i32,
        finished: Option<NaiveDateTime>,
        workflow: &str,
        grader: Option<i64>,
        kept: f64,
    ) -> Result<Option<Self>, Fallback> {
        let Some(user) = qs.user_id else {
            return Ok(None);
        };
        if quiz.quiz_type.as_deref() != Some("assignment") {
            return Ok(None);
        }
        let completed = workflow == "complete";
        if quiz.scoring_policy.as_deref() == Some("keep_highest")
            && quiz.points_possible.unwrap_or_default() as i64 != 0
            && qs.kept_score.is_some_and(|old| old >= kept)
            && !(completed && (grader.is_some() || qs.workflow_state == "pending_review"))
        {
            return Ok(None);
        }
        let questions = questions.as_array().unwrap_or_default();
        let ids = questions
            .iter()
            .filter_map(|q| q.get("assessment_question_id").and_then(Y::as_i64))
            .collect::<Vec<_>>();
        let pool = ctx.app.db.default_pool();
        let alignments = db::quiz_alignments(pool, &ids).await?;
        if alignments.is_empty() {
            return Ok(None);
        }
        let row = QuizOutcomeAttempt {
            submission: qs.id,
            quiz: quiz.id,
            course: course.id,
            root_account: course.root_account_id,
            user,
            attempt,
            finished,
        };
        let mut out = Self {
            row,
            delayed: vec![],
            grades: vec![],
            rollup: false,
        };
        if !ctx.app.test_mode {
            out.delayed = alignments.into_iter().flat_map(|a| a.questions).collect();
            out.delayed.sort_unstable();
            out.delayed.dedup();
            return Ok(Some(out));
        }
        if !completed && workflow != "graded" {
            return Ok(None);
        }

        out.calculate(ctx, course, quiz, questions, answers, alignments).await?;
        Ok(Some(out))
    }

    async fn calculate(
        &mut self,
        ctx: &Ctx,
        course: &Course,
        quiz: &QuizRow,
        questions: &[Y],
        answers: &Y,
        alignments: Vec<QuizAlignment>,
    ) -> Result<(), Fallback> {
        let pool = ctx.app.db.default_pool();
        let user = self.row.user;
        let site = crate::site_admin::id_at(&ctx.app, ctx.clock.now_naive()).await?;
        self.rollup = flag_enabled(
            ctx,
            ContextRef::Account(site),
            "outcomes_rollup_propagation",
        )
        .await?;
        let proficiency = if flag_enabled(
            ctx,
            ContextRef::Account(course.root_account_id),
            "account_level_mastery_scales",
        )
        .await?
        {
            sg::proficiency_scoring(pool, course.id, course.account_id).await?
        } else {
            None
        };
        let name = canvas_db::users_rows::user_name(pool, user)
            .await?
            .unwrap_or_default();
        let title = format!("{name}, {}", quiz.title.as_deref().unwrap_or_default());
        for key in alignments {
            let mut score = 0.0;
            let mut possible = 0.0;
            let mut items = Vec::new();
            for &aq in &key.questions {
                let question = questions
                    .iter()
                    .find(|q| q.get("assessment_question_id").and_then(Y::as_i64) == Some(aq))
                    .ok_or_else(|| {
                        Fallback::raised("RuntimeError", "Could not find valid question".to_owned())
                    })?;
                let id = question.get("id").and_then(Y::as_i64);
                let answer = answers
                    .as_array()
                    .unwrap_or_default()
                    .iter()
                    .find(|a| a.get("question_id").and_then(Y::as_i64) == id)
                    .ok_or_else(|| {
                        Fallback::raised("RuntimeError", "Could not find valid answer".to_owned())
                    })?;
                let points = yaml_f64(answer.get("points")).unwrap_or_default();
                let max = yaml_f64(question.get("points_possible")).unwrap_or_default();
                score += points;
                possible += max;
                let percent = (max != 0.0).then_some(points / max);
                let label = question.get("name").and_then(Y::as_str).unwrap_or_default();
                items.push((
                    aq,
                    QuizOutcomeScore {
                        title: truncate_text(&format!("{title}: {label}"), 250),
                        score: points,
                        possible: max,
                        percent,
                        mastery: percent.zip(key.mastery_score).map(|(p, m)| p >= m),
                    },
                ));
            }
            // LearningOutcome#rubric_criterion supplies the default scale
            // when the alignment has no custom criterion.
            let (pp, mp) = match sg::parse_outcome_scoring(key.outcome_data.as_deref()) {
                (None, None) if !key.outcome_data.as_deref().is_some_and(|s| s.contains("rubric_criterion")) => (Some(5.0), Some(3.0)),
                values => values,
            };
            let percent = sg::calculate_outcome_percent(
                Some(score),
                Some(possible),
                key.mastery_score,
                pp,
                mp,
                proficiency,
            );
            let grade = QuizOutcomeScore {
                title: truncate_text(&title, 250),
                score,
                possible,
                percent,
                mastery: percent.zip(key.mastery_score).map(|(p, m)| p >= m),
            };
            self.grades.push(ResultSet {
                key,
                grade,
                questions: items,
            });
        }
        Ok(())
    }

    pub async fn save(self, pool: &PgPool, now: NaiveDateTime) -> Result<(), Fallback> {
        if !self.delayed.is_empty() {
            use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, RubyValue as R};
            let records = self
                .delayed
                .into_iter()
                .map(|id| R::ActiveRecord {
                    class: "AssessmentQuestion".into(),
                    id,
                })
                .collect();
            let method = PerformableMethod::on_object(
                "Quizzes::SubmissionGrader",
                vec![(
                    R::Str("submission".into()),
                    R::ActiveRecord {
                        class: "Quizzes::QuizSubmission".into(),
                        id: self.row.submission,
                    },
                )],
                "update_outcomes",
            )
            .arg(R::Array(records))
            .arg(R::Int(self.row.submission))
            .arg(R::Int(i64::from(self.row.attempt)));
            let mut conn = pool.acquire().await?;
            canvas_jobs::ruby::enqueue(
                &mut conn,
                &RubyJob::PerformableMethod(method),
                &RubyOptions::default(),
                now,
            )
            .await
            .map_err(Fallback::after_write)?;
            return Ok(());
        }
        let mut questions = Vec::new();
        for r in self.grades {
            let Some((id, new, older)) =
                db::save_quiz_result(pool, &self.row, &r.key, &r.grade, now).await?
            else {
                continue;
            };
            if !older {
                sg::write_result_version(
                    pool,
                    "learning_outcome_results",
                    "LearningOutcomeResult",
                    id,
                    new,
                    &[
                        "content_tag_id",
                        "workflow_state",
                        "user_uuid",
                        "artifact_id",
                        "artifact_type",
                        "context_id",
                        "context_type",
                        "possible",
                        "score",
                        "percent",
                        "mastery",
                        "attempt",
                        "title",
                        "assessed_at",
                        "submitted_at",
                    ],
                    now,
                )
                .await?;
                if self.rollup {
                    sg::enqueue_student_outcome_rollup(pool, self.row.course, self.row.user, now)
                        .await?;
                }
            }
            for (aq, grade) in r.questions {
                questions.push((aq, id, r.key.outcome_id, grade));
            }
        }
        questions.sort_by_key(|(aq, _, _, _)| *aq);
        for (aq, result, outcome, grade) in questions {
            if let Some((id, new)) =
                db::save_question_result(pool, &self.row, result, outcome, aq, &grade, now).await?
            {
                sg::write_result_version(
                    pool,
                    "learning_outcome_question_results",
                    "LearningOutcomeQuestionResult",
                    id,
                    new,
                    &[
                        "learning_outcome_result_id",
                        "learning_outcome_id",
                        "score",
                        "possible",
                        "percent",
                        "mastery",
                        "attempt",
                        "title",
                        "submitted_at",
                        "assessed_at",
                    ],
                    now,
                )
                .await?;
            }
        }
        Ok(())
    }
}

/// Delayed SubmissionGrader jobs name the attempt that was graded, which
/// can already have moved into the submission's version history.
pub async fn update_outcomes(
    ctx: &Ctx,
    course: &Course,
    quiz: &QuizRow,
    qs: &QuizSubmissionRow,
    ids: &[i64],
    attempt: i32,
) -> Result<(), Fallback> {
    use canvas_core::yaml;
    let pool = ctx.app.db.default_pool();
    let alignments = db::quiz_alignments(pool, ids).await?;
    if alignments.is_empty() {
        return Ok(());
    }
    let decode = |text: &str| yaml::decode(text)
        .map_err(|e| Fallback::raised("RuntimeError", e.to_string()));
    let (questions, answers, finished) = if qs.attempt == Some(attempt) {
        if !matches!(qs.workflow_state.as_str(), "complete" | "graded") {
            return Ok(());
        }
        (decode(qs.quiz_data.as_deref().unwrap_or(""))?,
         decode(qs.submission_data.as_deref().unwrap_or(""))?, qs.finished_at.and_then(|t| t.naive()))
    } else {
        let mut saved = None;
        for (_, raw) in db::quiz_submission_versions_raw(pool, qs.id).await?.into_iter().rev() {
            let version = decode(&raw)?;
            if version.get("attempt").and_then(Y::as_i64) == Some(i64::from(attempt)) {
                saved = Some(version);
                break;
            }
        }
        let version = saved.ok_or_else(|| Fallback::raised("RuntimeError", "Missing quiz attempt".to_owned()))?;
        if !matches!(version.get("workflow_state").and_then(Y::as_str), Some("complete" | "graded")) {
            return Ok(());
        }
        let field = |key: &str| match version.get(key) {
            Some(Y::Str(raw)) => decode(raw),
            other => Ok(other.cloned().unwrap_or(Y::Nil)),
        };
        let finished = version.get("finished_at").and_then(crate::routes::dashboard::page_views::yaml_time_to_naive);
        (field("quiz_data")?, field("submission_data")?, finished)
    };
    let user = qs.user_id.ok_or_else(|| Fallback::raised("RuntimeError", "Missing quiz user".to_owned()))?;
    let mut results = Outcomes {
        row: QuizOutcomeAttempt {
            submission: qs.id,
            quiz: quiz.id,
            course: course.id,
            root_account: course.root_account_id,
            user,
            attempt,
            finished,
        },
        delayed: vec![],
        grades: vec![],
        rollup: false,
    };
    results.calculate(ctx, course, quiz, questions.as_array().unwrap_or_default(), &answers, alignments).await?;
    results.save(pool, ctx.clock.now_naive()).await
}
