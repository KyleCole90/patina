//! QuizRegrader invoked at the end of SubmissionGrader. Resolve questions,
//! versions, answer serializers and notification policies before saving.
use std::collections::{HashMap, HashSet};

use canvas_core::yaml::{self, Value as Y};
use canvas_db::{
    PgPool, notify_store as notify,
    quizzes_store::{self as db, QuizRow, QuizSubmissionRow},
};
use chrono::NaiveDateTime;
use serde_json::{Value, json};

use super::{
    common::{decode_yaml_json, json_to_yaml, yaml_to_json},
    grader,
    score_updates::{hash_set, yaml_f64},
    take_page,
};
use crate::api::Fallback;

/// Answer#regrade! saves the original points as a Ruby BigDecimal.
/// Psych uses groups of nine significant digits in its dump string.
fn original_score(value: f64) -> Y {
    let Some(decimal) = grader::Decimal::parse(&value.to_string()) else {
        return Y::Float(value);
    };
    let (sign, digits, exponent) = decimal.ruby_split();
    if digits == "0" {
        return Y::BigDecimal("9:0.0".into());
    }
    let capacity = digits.len().div_ceil(9) * 9;
    let minus = if sign < 0 { "-" } else { "" };
    Y::BigDecimal(format!("{capacity}:{minus}0.{digits}e{exponent}"))
}

struct Question {
    option: String,
    data: Value,
}

pub(super) struct Attempt {
    pub answers: Y,
    pub questions: Y,
    pub score: f64,
}

pub(super) struct Run {
    id: i64,
    versions: Vec<(i64, String)>,
    pub current: Option<Attempt>,
    broadcast: Option<Broadcast>,
}

struct Broadcast {
    notification: notify::Notification,
    plan: notify::Plan,
    rendered: Vec<notify::Rendered>,
    course_id: i64,
    course: String,
    title: String,
    link: String,
}

impl Question {
    /// Answer#regrade! returns the change in points, preserving the score
    /// from the very first regrade. Correctness follows the new answer key
    /// even when a policy awards full credit.
    fn rescore(&self, id: i64, answer: &mut Y) -> Result<f64, Fallback> {
        if self.option == "no_regrade" {
            return Ok(0.0);
        }
        let mut params = yaml_to_json(answer)
            .as_object()
            .cloned()
            .unwrap_or_default();
        let old = yaml_f64(answer.get("points")).unwrap_or_default();
        let original = yaml_f64(answer.get("score_before_regrade")).unwrap_or(old);
        let correct = params.get("correct") == Some(&Value::Bool(true));
        if self.data["question_type"] == "multiple_answers_question" {
            for (key, value) in params.clone() {
                if key.contains("answer") {
                    params.insert(format!("question_{id}_{key}"), value);
                }
            }
        } else {
            let text = params.get("text").cloned().unwrap_or(Value::Null);
            params.insert(format!("question_{id}"), text);
        }
        let mut scored = grader::score_question(&self.data, &params)?;
        if self.option == "full_credit"
            || (self.option == "current_and_previous_correct" && correct)
        {
            scored.points = grader::GradedPoints::Float(
                self.data["points_possible"].as_f64().unwrap_or_default(),
            );
        }
        let delta = scored.points.as_f64() - old;
        *answer = scored.to_yaml();
        if let Y::Hash(entries) = answer {
            entries.push((
                Y::Symbol("regrade_option".into()),
                Y::Str(self.option.clone()),
            ));
            entries.push((Y::Symbol("score_before_regrade".into()), original_score(original)));
        }
        Ok(delta)
    }
}

impl Attempt {
    fn rescore(&mut self, keys: &HashMap<i64, Question>) -> Result<bool, Fallback> {
        let mut submitted = HashSet::new();
        if let Y::Array(answers) = &mut self.answers {
            for answer in answers {
                let Some(id) = answer.get("question_id").and_then(Y::as_i64) else {
                    continue;
                };
                if let Some(key) = keys.get(&id) {
                    submitted.insert(id);
                    self.score += key.rescore(id, answer)?;
                }
            }
        }
        let mut position = 0;
        if let Y::Array(questions) = &mut self.questions {
            for question in questions {
                let id = question.get("id").and_then(Y::as_i64).unwrap_or_default();
                if !submitted.contains(&id) {
                    if question.get("question_type").and_then(Y::as_str)
                        != Some("text_only_question")
                    {
                        position += 1;
                    }
                    continue;
                }
                let mut data = keys[&id].data.clone();
                take_page::decorate_submission_question(&mut data, &mut position, false)?;
                if let Y::Hash(entries) | Y::HashWithIndifferentAccess(entries) = question {
                    entries.retain(|(key, _)| matches!(key, Y::Str(k) | Y::Symbol(k)
                        if matches!(k.as_str(), "id" | "position" | "name" | "question_name" | "published_at")));
                    if let Some(fields) = data.as_object() {
                        for (key, value) in fields {
                            if key != "question_id" && key != "id" {
                                hash_set(entries, key, json_to_yaml(value));
                            }
                        }
                    }
                }
            }
        }
        Ok(!submitted.is_empty())
    }
}

impl Run {
    pub async fn plan(
        pool: &PgPool,
        quiz: &QuizRow,
        submission: &QuizSubmissionRow,
        current: Attempt,
        origin: &str,
    ) -> Result<Option<Self>, Fallback> {
        let version = db::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
        let Some((id, first)) = db::current_regrade_run(pool, quiz.id, version).await? else {
            return Ok(None);
        };
        let mut run = Self::plan_version(pool, quiz, submission, current, id, version, false).await?;
        run.broadcast = Self::for_batch(pool, quiz, id, first, origin).await?.broadcast;
        Ok(Some(run))
    }

    pub async fn plan_version(
        pool: &PgPool,
        quiz: &QuizRow,
        submission: &QuizSubmissionRow,
        mut current: Attempt,
        id: i64,
        version: i64,
        saved_attempt: bool,
    ) -> Result<Self, Fallback> {
        let mut keys = HashMap::new();
        for (qid, option) in db::current_regrade_options(pool, quiz.id, version).await? {
            let question = db::find_active_quiz_question(pool, quiz.id, qid)
                .await?
                .ok_or_else(|| Fallback::nil_method("question_data"))?;
            let mut data =
                decode_yaml_json(question.question_data.as_deref())?.unwrap_or_else(|| json!({}));
            if let Some(gid) = question.quiz_group_id
                && let Some(group) = db::find_quiz_group(pool, quiz.id, gid).await?
                && group.pick_count.is_some()
            {
                data["points_possible"] = json!(group.question_points);
            }
            if option != "no_regrade" {
                data["id"] = json!(qid);
                data["question_id"] = json!(qid);
            }
            keys.insert(qid, Question { option, data });
        }
        let mut changed = current.rescore(&keys)?;
        let mut versions = Vec::new();
        let mut seen = HashSet::new();
        if !saved_attempt {
            seen.insert(i64::from(submission.attempt.unwrap_or(0)));
        }
        for (number, raw) in db::quiz_submission_versions_raw(pool, submission.id)
            .await?
            .into_iter()
            .rev()
        {
            let model = crate::api::raised::yaml(&raw)?;
            let attempt = model.get("attempt").and_then(Y::as_i64).unwrap_or_default();
            if !seen.insert(attempt) {
                continue;
            }
            let score = yaml_f64(model.get("score")).unwrap_or_default();
            let original = yaml_f64(model.get("score_before_regrade")).unwrap_or(score);
            let mut old = Attempt {
                answers: model.get("submission_data").cloned().unwrap_or(Y::Nil),
                questions: model.get("quiz_data").cloned().unwrap_or(Y::Nil),
                score,
            };
            changed |= old.rescore(&keys)?;
            // Keep the time zone and alias identities of the saved attempt.
            use yaml::RubyValue as R;
            let mut saved = yaml::decode_ruby(&raw)
                .map_err(|e| Fallback::raised("RuntimeError", e.to_string()))?;
            if let R::Hash(attrs) | R::HashWithIndifferentAccess(attrs) = &mut saved {
                for (key, value) in attrs.iter_mut() {
                    let (R::Str(name) | R::Symbol(name)) = key else { continue };
                    match name.as_str() {
                        "score_before_regrade" => *value = R::Float(original),
                        "score" => *value = R::Float(old.score),
                        "submission_data" => *value = R::from(old.answers.clone()),
                        "quiz_data" => *value = R::from(old.questions.clone()),
                        _ => {}
                    }
                }
            }
            versions.push((number, yaml::encode_ruby(&saved)));
        }
        Ok(Self { id, versions, current: changed.then_some(current), broadcast: None })
    }

    pub async fn for_batch(
        pool: &PgPool, quiz: &QuizRow, id: i64, first: bool, origin: &str,
    ) -> Result<Self, Fallback> {
        let broadcast = if first
            && let Some(n) = notify::notification_by_name(pool, "Quiz Regrade Finished").await?
        {
            let teachers = db::regrade_teacher_ids(pool, quiz.context_id).await?;
            let root = notify::course_root_account_id(pool, quiz.context_id).await?;
            let plan = notify::plan_for(pool, &n, &teachers, &[quiz.context_id], Some(root), None, None).await?;
            let course = canvas_db::submissions_rows::course_name(pool, quiz.context_id)
                .await?
                .unwrap_or_default();
            let title = quiz.title.as_deref().unwrap_or("");
            let link = format!("{origin}/courses/{}/quizzes/{}", quiz.context_id, quiz.id);
            let rendered = plan.deliveries.iter().map(|_| notify::Rendered {
                subject: format!("Quiz Regrade Finished: {title}, {course}"),
                body: format!("A regrade has finished for the quiz {title}\n\nYou can view the quiz here:\n{link}"),
                html_body: format!("<p>A regrade has finished for the quiz {}</p>", super::show_page::html_escape(title)),
                url: Some(link.clone()), from_name: None, reply_to_name: None,
            }).collect();
            Some(Broadcast {
                notification: n, plan, rendered, course_id: quiz.context_id, course, title: title.to_owned(), link,
            })
        } else {
            None
        };
        Ok(Self { id, versions: Vec::new(), current: None, broadcast })
    }

    pub async fn start(
        &self,
        pool: &PgPool,
        qs_id: i64,
        now: NaiveDateTime,
    ) -> Result<i64, Fallback> {
        let run = db::start_regrade_run(pool, self.id, now).await?;
        self.update_versions(pool, qs_id).await?;
        Ok(run)
    }

    pub async fn update_versions(&self, pool: &PgPool, qs_id: i64) -> Result<(), Fallback> {
        if self.current.is_some() {
            for (number, data) in &self.versions {
                db::update_quiz_submission_version_yaml(pool, qs_id, *number, data).await?;
            }
        }
        Ok(())
    }

    pub async fn finish(
        self,
        pool: &PgPool,
        run: i64,
        root: i64,
        now: NaiveDateTime,
    ) -> Result<(), Fallback> {
        db::finish_regrade_run(pool, run, now).await?;
        if let Some(Broadcast { notification, plan, rendered, course_id, course, title, link }) = self.broadcast {
            let shard = canvas_db::default_shard_id(pool).await?;
            let mut summaries = Vec::with_capacity(plan.summaries.len());
            for summary in &plan.summaries {
                summaries.push(notify::SummaryText {
                    subject: format!("Quiz Regraded: {title}, {course}"),
                    url: Some(link.clone()),
                    body: format!("\nA regrade has finished for your quiz {title}.\n"),
                    send_at: crate::notifications::summary_send_at(summary, shard, now).map_err(Fallback::after_write)?,
                });
            }
            let stream = notify::StreamCtx { context_type: "Course", context_id: course_id, short_name: &course };
            notify::write_full(
                pool, &notification, &plan, "Quizzes::QuizRegradeRun", run, Some(root), &rendered,
                &summaries, &[], &stream, now,
            ).await?;
        }
        Ok(())
    }
}
