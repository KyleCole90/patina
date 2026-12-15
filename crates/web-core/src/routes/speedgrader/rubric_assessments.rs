//! The part of `routes::speedgrader::rubric_assessments` other areas use; the rest is in
//! rust/crates/web-submissions/src/routes/speedgrader/rubric_assessments.rs.

use canvas_core::yaml;
use canvas_db::grade_calculator::ruby_round;
use canvas_db::speedgrader_rows as db;
use serde_json::{Map, Value, json};

use super::common::{json_f64, opt_time, yaml_to_json};
use crate::api::Fallback;

/// Maximum and mastery points from the nearest course or account scale.
pub async fn proficiency_scoring(
    pool: &canvas_db::PgPool, course_id: i64, account_id: i64,
) -> Result<Option<(f64, f64)>, Fallback> {
    use canvas_db::outcomes_rubrics_rows as or_db;
    let mut ratings = None;
    if let Some(p) = or_db::find_outcome_proficiency(pool, "Course", course_id, true).await? {
        ratings = Some(or_db::proficiency_ratings(pool, p.id).await?);
    } else {
        let chain = or_db::account_chain_ids(pool, account_id).await?;
        for &aid in &chain {
            if let Some(p) = or_db::find_outcome_proficiency(pool, "Account", aid, true).await? {
                ratings = Some(or_db::proficiency_ratings(pool, p.id).await?);
                break;
            }
        }
    }
    if let Some(rs) = ratings {
        if let (Some(pp), Some(mp)) = (
            rs.first().map(|r| r.points),
            rs.iter().find(|r| r.mastery).map(|r| r.points),
        ) {
            return Ok(Some((pp, mp)));
        }
    }
    Ok(None)
}

pub async fn write_result_version(
    pool: &canvas_db::PgPool, table: &'static str, model: &'static str, id: i64,
    new_record: bool, leading: &[&str], now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::assignment_versions as versions;
    let attrs = versions::load_table_attrs(pool, table, id)
        .await
        .map_err(Fallback::after_write)?;
    let yaml = if new_record {
        attrs.new_record_version_yaml()
    } else {
        attrs.version_yaml(leading)
    };
    let mut tx = pool.begin().await.map_err(canvas_db::Error::from)?;
    versions::insert_typed_version(&mut tx, model, id, &yaml, i32::MAX, now)
        .await
        .map_err(canvas_db::Error::from)?;
    tx.commit().await.map_err(canvas_db::Error::from)?;
    Ok(())
}

pub fn parse_outcome_scoring(raw: Option<&str>) -> (Option<f64>, Option<f64>) {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return (None, None);
    };
    let Ok(parsed) = yaml::decode(s) else {
        return (None, None);
    };
    let val = yaml_to_json(&parsed);
    let rc = val.get("rubric_criterion").and_then(Value::as_object);
    let Some(rc) = rc else {
        return (None, None);
    };
    let pp = rc
        .get("points_possible")
        .or_else(|| rc.get("points"))
        .and_then(Value::as_f64);
    let mp = rc.get("mastery_points").and_then(Value::as_f64);
    (pp, mp)
}

pub fn calculate_outcome_percent(
    score: Option<f64>,
    possible: Option<f64>,
    alignment_mastery: Option<f64>,
    outcome_points_possible: Option<f64>,
    outcome_mastery_points: Option<f64>,
    proficiency_scoring: Option<(f64, f64)>,
) -> Option<f64> {
    let sc = score?;
    let parent_mastery = match proficiency_scoring {
        Some((pp, mp)) if pp > 0.0 && mp > 0.0 => Some(mp / pp),
        Some(_) => None,
        None => match (outcome_mastery_points, outcome_points_possible) {
            (Some(mp), Some(pp)) if mp > 0.0 && pp > 0.0 => Some(mp / pp),
            _ => None,
        },
    };
    let scale_data = match (parent_mastery, alignment_mastery) {
        (Some(pm), Some(am)) if pm > 0.0 && am > 0.0 => Some((pm / am, am)),
        _ => None,
    };
    let fallback_pct = || {
        if let Some((pp, _)) = proficiency_scoring.filter(|&(pp, _)| pp > 0.0) {
            Some(sc / pp)
        } else if let Some(mp) = outcome_mastery_points.filter(|&m| m > 0.0) {
            Some(sc / mp)
        } else {
            None
        }
    };
    let pct = if let (Some((scale_percent, align_m)), Some(poss)) = (scale_data, possible) {
        if (scale_percent - 1.0).abs() > f64::EPSILON {
            let scale_points = (poss / scale_percent) - poss;
            let scale_cutoff = poss - (poss * align_m);
            let percent_to_scale = (sc + scale_cutoff) - poss;
            let raw = if percent_to_scale > 0.0 && scale_cutoff > 0.0 {
                let adj = (percent_to_scale / scale_cutoff) * scale_points;
                ((sc + adj) / poss) * scale_percent
            } else {
                (sc / poss) * scale_percent
            };
            Some(ruby_round(raw, 4))
        } else if poss > 0.0 {
            Some(sc / poss)
        } else {
            fallback_pct()
        }
    } else if let Some(poss) = possible.filter(|&p| p > 0.0) {
        Some(sc / poss)
    } else {
        fallback_pct()
    };
    pct.filter(|p| p.is_finite())
}

pub fn format_points_grade(score: f64) -> String {
    let rounded = (score * 100.0).round() / 100.0;
    if (rounded - rounded.trunc()).abs() < f64::EPSILON {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded}")
    }
}

pub fn submission_attrs_map(sub: &db::SgSubmission) -> Map<String, Value> {
    let turnitin = sub
        .turnitin_data
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| yaml::decode(s).ok())
        .map(|y| yaml_to_json(&y))
        .unwrap_or_else(|| Value::Object(Map::new()));
    let mut m = Map::new();
    m.insert("id".into(), json!(sub.id));
    m.insert("body".into(), json!(sub.body));
    m.insert("url".into(), json!(sub.url));
    m.insert("attachment_id".into(), json!(sub.attachment_id));
    m.insert("grade".into(), json!(sub.grade));
    m.insert("score".into(), sub.score.map_or(Value::Null, json_f64));
    m.insert("submitted_at".into(), opt_time(sub.submitted_at));
    m.insert("assignment_id".into(), json!(sub.assignment_id));
    m.insert("user_id".into(), json!(sub.user_id));
    m.insert("submission_type".into(), json!(sub.submission_type));
    m.insert("workflow_state".into(), json!(sub.workflow_state));
    m.insert("created_at".into(), opt_time(sub.created_at));
    m.insert("updated_at".into(), opt_time(sub.updated_at));
    m.insert("group_id".into(), json!(sub.group_id));
    m.insert("attachment_ids".into(), json!(sub.attachment_ids));
    m.insert("processed".into(), json!(sub.processed));
    m.insert(
        "grade_matches_current_submission".into(),
        json!(sub.grade_matches_current_submission),
    );
    m.insert(
        "published_score".into(),
        sub.published_score.map_or(Value::Null, json_f64),
    );
    m.insert("published_grade".into(), json!(sub.published_grade));
    m.insert("graded_at".into(), opt_time(sub.graded_at));
    m.insert(
        "student_entered_score".into(),
        sub.student_entered_score.map_or(Value::Null, json_f64),
    );
    m.insert("grader_id".into(), json!(sub.grader_id));
    m.insert("media_comment_id".into(), json!(sub.media_comment_id));
    m.insert("media_comment_type".into(), json!(sub.media_comment_type));
    m.insert("quiz_submission_id".into(), json!(sub.quiz_submission_id));
    m.insert(
        "submission_comments_count".into(),
        json!(sub.submission_comments_count),
    );
    m.insert("attempt".into(), json!(sub.attempt));
    m.insert("media_object_id".into(), json!(sub.media_object_id));
    m.insert("turnitin_data".into(), turnitin);
    m.insert("cached_due_date".into(), opt_time(sub.cached_due_date));
    m.insert("excused".into(), json!(sub.excused));
    m.insert("graded_anonymously".into(), json!(sub.graded_anonymously));
    m.insert("late_policy_status".into(), json!(sub.late_policy_status));
    m.insert(
        "points_deducted".into(),
        sub.points_deducted.map_or(Value::Null, json_f64),
    );
    m.insert("grading_period_id".into(), json!(sub.grading_period_id));
    m.insert("seconds_late_override".into(), json!(sub.seconds_late_override));
    m.insert("lti_user_id".into(), json!(sub.lti_user_id));
    m.insert("anonymous_id".into(), json!(sub.anonymous_id));
    m.insert("last_comment_at".into(), opt_time(sub.last_comment_at));
    m.insert("extra_attempts".into(), json!(sub.extra_attempts));
    m.insert("posted_at".into(), opt_time(sub.posted_at));
    m.insert("cached_quiz_lti".into(), json!(sub.cached_quiz_lti));
    m.insert("cached_tardiness".into(), json!(sub.cached_tardiness));
    m.insert("course_id".into(), json!(sub.course_id));
    m.insert("root_account_id".into(), json!(sub.root_account_id));
    m.insert("redo_request".into(), json!(sub.redo_request.unwrap_or(false)));
    m.insert(
        "resource_link_lookup_uuid".into(),
        json!(sub.resource_link_lookup_uuid),
    );
    m.insert("proxy_submitter_id".into(), json!(sub.proxy_submitter_id));
    m.insert(
        "custom_grade_status_id".into(),
        json!(sub.custom_grade_status_id),
    );
    m.insert("sticker".into(), json!(sub.sticker));
    m.insert("body_word_count".into(), json!(sub.body_word_count));
    m.insert("lti_id".into(), json!(sub.lti_id));
    m.insert("real_submitter_id".into(), json!(sub.real_submitter_id));
    m.insert("posted_comments_at".into(), opt_time(sub.posted_comments_at));
    m
}
