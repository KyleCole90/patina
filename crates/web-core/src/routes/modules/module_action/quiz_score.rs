//! Submission#update_quiz_submission and QuizSubmission#set_final_score.
use super::{ActionEnv, assignment_module_action, ev};
use crate::api::{Fallback, raised};
use canvas_core::yaml::{self, Value as Y};
use canvas_db::quizzes_store as qdb;

pub async fn apply(
    ctx: ActionEnv<'_>,
    qs_id: i64,
    sub_id: i64,
    assignment_id: i64,
    score: Option<f64>,
    entered_score: Option<f64>,
    graded: bool,
) -> Result<(), Fallback> {
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    let Some(qs) = qdb::find_quiz_submission(pool, None, qs_id, false).await? else {
        return Err(Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method 'kept_score' for nil".into(),
        }));
    };
    if entered_score == qs.kept_score {
        return Ok(());
    }
    let Some(final_score) = score else {
        return Ok(());
    };
    let Some(quiz) = qdb::find_quiz_by_id(pool, qs.quiz_id).await? else {
        return Ok(());
    };
    let versions = qdb::quiz_submission_versions_raw(pool, qs_id).await?;
    let Some((version_number, version_yaml)) = versions.last() else {
        return Ok(());
    };
    let doc = raised::yaml(version_yaml)?;
    let num = |d: &Y, k: &str| d.get(k).and_then(|v| v.as_f64());
    let old_score = num(&doc, "score").ok_or_else(|| {
        Fallback::after_write(crate::after_write::RubyError {
            class: "NoMethodError",
            message: "undefined method '-' for nil".into(),
        })
    })?;
    let old_fudge = num(&doc, "fudge_points").unwrap_or(0.0);
    let new_fudge = final_score - (old_score - old_fudge);

    // keep_highest: `to_be_kept_score < highest_score_so_far(version.id)`
    let mut manually_scored = false;
    if quiz.scoring_policy.as_deref() == Some("keep_highest") {
        // `scores[attempt] = score` (already `final_score`), then the newest version per attempt
        let attempt = qs.attempt;
        let mut scores: Vec<(i64, f64)> = Vec::new();
        if let Some(a) = attempt {
            scores.push((a.into(), final_score));
        }
        for (_, y) in versions.iter().rev().skip(1) {
            let d = crate::api::raised::yaml(y)?;
            let a = d.get("attempt").and_then(|v| v.as_i64()).unwrap_or(0);
            if !scores.iter().any(|(x, _)| *x == a) {
                scores.push((a, num(&d, "score").unwrap_or(0.0)));
            }
        }
        if scores
            .iter()
            .map(|(_, s)| *s)
            .fold(None, |m: Option<f64>, s| Some(m.map_or(s, |m| m.max(s))))
            .is_some_and(|h| final_score < h)
        {
            manually_scored = true;
        }
    }

    // `update_submission_version(version, %i[score fudge_points manually_scored])`
    let stamp = now.and_utc().format("%Y-%m-%d %H:%M:%S UTC");
    let code = format!("was {} until {stamp}", ruby_to_s(Some(old_score)));
    let new_yaml = replace_top_level(
        &version_yaml,
        &[
            ("temporary_user_code", psych_scalar(&Y::Str(code))),
            ("score", psych_scalar(&Y::Float(final_score))),
            ("fudge_points", psych_scalar(&Y::Float(new_fudge))),
            ("manually_scored", psych_scalar(&Y::Bool(manually_scored))),
        ],
    );

    let cleaned = clean_essay_responses(&qs)?;
    qdb::update_quiz_submission_version_yaml(pool, qs_id, *version_number, &new_yaml).await?;
    canvas_db::submissions_grading::save_quiz_final_score(
        pool,
        &qs,
        sub_id,
        graded,
        final_score,
        new_fudge,
        manually_scored,
        cleaned.as_deref(),
        now,
    )
    .await?;
    if let Some(uid) = qs.user_id {
        if qs.workflow_state == "pending_review" && qs.submission_id.is_none() {
            qdb::complete_quiz_planner_override(pool, qs.quiz_id, uid, now).await?;
        }
        if let Some(asg) = ev::action_assignment(pool, assignment_id).await? {
            if qs.is_completed() || qs.score.is_some() {
                assignment_module_action(ctx, &asg, uid, "scored", score)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            if qs.finished_at.is_some() {
                assignment_module_action(ctx, &asg, uid, "submitted", score)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
    }
    Ok(())
}

/// QuizSubmission#sanitize_responses uses a question-id keyed hash
/// during an attempt and an array of answers after grading.
pub fn clean_essay_responses(qs: &qdb::QuizSubmissionRow) -> Result<Option<String>, Fallback> {
    let (Some(raw), Some(quiz_data)) = (qs.submission_data.as_deref(), qs.quiz_data.as_deref()) else {
        return Ok(None);
    };
    if !quiz_data.contains("essay_question") {
        return Ok(None);
    }
    let questions = raised::yaml(quiz_data)?;
    let mut data = raised::yaml(raw)?;
    let mut changed = false;
    for q in questions.as_array().unwrap_or_default() {
        if q.get("question_type").and_then(Y::as_str) != Some("essay_question") {
            continue;
        }
        let Some(id) = q.get("id").and_then(Y::as_i64) else {
            continue;
        };
        let (row, key) = match &mut data {
            Y::Array(answers) => {
                let Some(a) = answers
                    .iter_mut()
                    .find(|a| a.get("question_id").and_then(Y::as_i64) == Some(id))
                else {
                    continue;
                };
                (a, "text".to_owned())
            }
            hash => (hash, format!("question_{id}")),
        };
        let (Y::Hash(items) | Y::HashWithIndifferentAccess(items)) = row else {
            continue;
        };
        let Some((_, text)) = items
            .iter_mut()
            .find(|(k, _)| matches!(k,Y::Str(s)|Y::Symbol(s) if *s==key))
        else {
            continue;
        };
        let cleaned = Y::Str(crate::user_content::sanitize(text.as_str().unwrap_or_default())?);
        if cleaned != *text {
            *text = cleaned;
            changed = true;
        }
    }
    Ok(changed.then(|| yaml::encode(&data)))
}

/// One scalar as Psych writes it after `key:` (nil is `key: `).
pub fn psych_scalar(v: &canvas_core::yaml::Value) -> String {
    if matches!(v, canvas_core::yaml::Value::Nil) {
        return String::new();
    }
    let s = canvas_core::yaml::encode(v);
    let s = s.strip_prefix("--- ").unwrap_or(&s);
    s.strip_suffix("\n...\n")
        .or_else(|| s.strip_suffix('\n'))
        .unwrap_or(s)
        .to_string()
}

/// Replaces top-level `key: value` lines of a version YAML.
pub fn replace_top_level(yaml: &str, edits: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(yaml.len() + 64);
    for line in yaml.split_inclusive('\n') {
        let hit = edits
            .iter()
            .find(|(k, _)| line.strip_prefix(k).is_some_and(|rest| rest.starts_with(':')));
        match hit {
            Some((k, v)) => {
                out.push_str(k);
                out.push_str(": ");
                out.push_str(v);
                out.push('\n');
            }
            None => out.push_str(line),
        }
    }
    out
}

/// Ruby `Float#to_s` / `nil.to_s` inside string interpolation.
pub fn ruby_to_s(v: Option<f64>) -> String {
    v.map(|x| psych_scalar(&canvas_core::yaml::Value::Float(x)))
        .unwrap_or_default()
}
