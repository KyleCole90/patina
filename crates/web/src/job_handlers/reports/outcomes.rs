//! Canvas assignment and classic quiz results for the two account-level
//! outcome reports. Both reports use the same proficiency and rating rules.
use super::{Result, row};
use canvas_db::{self as db, outcomes_rubrics_rows as rubric};
use canvas_jobs::chrono::NaiveDateTime;
use canvas_web_core::routes::outcomes_rubrics::common::{OutcomeCriterion, ResolvedProficiency};
use sqlx::{PgPool, Row};

const MAP:&str="SELECT ARRAY[u.sortable_name,u.id::text,p.sis_user_id,a.title,a.id::text],
  sub.submitted_at submitted,sub.score::float8 submitted_score,lo.short_description,lo.id outcome,
  r.attempt::text,r.score::float8 score,r.possible::float8 possible,r.mastery,r.hide_points,
  NULL::float8 percent,NULL::text question,NULL::text question_id,false quiz,
  c.id course,acct.id account,a.id assignment,lo.data,
  ARRAY[c.name,c.id::text,c.sis_source_id,s.name,s.id::text,s.sis_source_id,NULL,lo.display_name] context_fields,
  ARRAY[g.title,g.id::text,acct.id::text,acct.name,e.workflow_state] account_fields
 FROM pseudonyms p JOIN users u ON p.user_id=u.id JOIN (
    SELECT DISTINCT user_id,course_id,course_section_id,workflow_state FROM enrollments
    WHERE type='StudentEnrollment' AND root_account_id=$1 AND workflow_state<>'deleted'
 ) e ON e.user_id=p.user_id JOIN courses c ON c.id=e.course_id AND c.root_account_id=$1
 JOIN accounts acct ON acct.id=c.account_id JOIN course_sections s ON s.id=e.course_section_id
 JOIN assignments a ON a.context_type='Course' AND a.context_id=c.id AND a.type='Assignment'
 JOIN content_tags ct ON ct.content_id=a.id AND ct.content_type='Assignment'
 JOIN learning_outcomes lo ON lo.id=ct.learning_outcome_id
 JOIN content_tags link ON link.content_id=lo.id AND link.context_id=$2 AND link.context_type='Account'
   AND link.tag_type='learning_outcome_association' AND link.workflow_state<>'deleted'
 JOIN learning_outcome_groups g ON g.id=link.associated_asset_id AND link.associated_asset_type='LearningOutcomeGroup'
 LEFT JOIN learning_outcome_results r ON r.user_id=p.user_id AND r.content_tag_id=ct.id
 LEFT JOIN submissions sub ON sub.assignment_id=a.id AND sub.user_id=p.user_id AND sub.workflow_state NOT IN ('deleted','unsubmitted')
 WHERE p.account_id=$1 AND ct.tag_type='learning_outcome' AND ct.workflow_state<>'deleted'
   AND (r.id IS NULL OR (r.workflow_state<>'deleted' AND r.artifact_type<>'Submission'))
   AND p.workflow_state<>'deleted' AND c.workflow_state IN ('available','completed')
   AND ($3::bigint IS NULL OR c.enrollment_term_id=$3) AND ($1=$2 OR EXISTS(SELECT FROM course_account_associations ca WHERE ca.account_id=$2
     AND ca.course_id=c.id AND ca.course_section_id IS NULL)) ORDER BY p.id";

const RESULTS:&str="SELECT DISTINCT ON (u.id,lo.id,c.id,p.id,s.id,r.id,qr.id,q.id,a.id,sub.id,qs.id,aq.id)
  ARRAY[u.sortable_name,u.id::text,p.sis_user_id,coalesce(q.title,a.title),coalesce(q.id,a.id)::text,
    CASE WHEN r.association_type IN ('Quiz','Quizzes::Quiz') THEN 'quiz' WHEN ct.content_type='Assignment' THEN 'assignment' END],
  coalesce(qs.finished_at,sub.submitted_at) submitted,coalesce(qs.score,sub.score)::float8 submitted_score,
  lo.short_description,lo.id outcome,coalesce(qr.attempt,r.attempt)::text attempt,coalesce(qr.score,r.score)::float8 score,
  coalesce(qr.possible,r.possible)::float8 possible,coalesce(qr.mastery,r.mastery) mastery,r.hide_points,r.percent::float8 percent,
  aq.name question,aq.id::text question_id,q.id IS NOT NULL quiz,c.id course,acct.id account,a.id assignment,lo.data,
  ARRAY[c.name,c.id::text,c.sis_source_id,s.name,s.id::text,s.sis_source_id,NULL,lo.display_name] context_fields,
  ARRAY[g.title,g.id::text,acct.id::text,acct.name,e.workflow_state] account_fields
 FROM content_tags link JOIN learning_outcome_groups g ON g.id=link.associated_asset_id
   AND link.associated_asset_type='LearningOutcomeGroup'
 JOIN learning_outcomes lo ON lo.id=link.content_id AND link.content_type='LearningOutcome'
 JOIN learning_outcome_results r ON r.learning_outcome_id=lo.id JOIN content_tags ct ON ct.id=r.content_tag_id
 JOIN users u ON u.id=r.user_id JOIN pseudonyms p ON p.user_id=u.id JOIN courses c ON c.id=r.context_id
 JOIN accounts acct ON acct.id=c.account_id JOIN enrollments e ON e.type='StudentEnrollment' AND e.root_account_id=$1
   AND e.user_id=u.id AND e.course_id=c.id AND e.workflow_state<>'deleted'
 JOIN course_sections s ON e.course_section_id=s.id
 LEFT JOIN learning_outcome_question_results qr ON qr.learning_outcome_result_id=r.id
 LEFT JOIN quizzes q ON q.id=r.association_id AND r.association_type IN ('Quiz','Quizzes::Quiz')
 LEFT JOIN assignments a ON a.type='Assignment' AND ((a.id=ct.content_id AND ct.content_type='Assignment') OR a.id=q.assignment_id)
 LEFT JOIN submissions sub ON sub.assignment_id=a.id AND sub.user_id=u.id AND sub.workflow_state NOT IN ('deleted','unsubmitted')
 LEFT JOIN quiz_submissions qs ON qs.id=r.artifact_id AND r.artifact_type IN ('QuizSubmission','Quizzes::QuizSubmission')
 LEFT JOIN assessment_questions aq ON aq.id=qr.associated_asset_id AND qr.associated_asset_type='AssessmentQuestion'
 WHERE link.context_id=$2 AND link.context_type='Account' AND link.tag_type='learning_outcome_association'
   AND link.workflow_state<>'deleted' AND ct.workflow_state<>'deleted' AND r.workflow_state<>'deleted'
   AND r.artifact_type<>'Submission' AND p.workflow_state<>'deleted' AND c.workflow_state IN ('available','completed')
   AND ($3::bigint IS NULL OR c.enrollment_term_id=$3) AND ($1=$2 OR EXISTS(SELECT FROM course_account_associations ca WHERE ca.account_id=$2 AND ca.course_id=c.id
     AND ca.course_section_id IS NULL)) ORDER BY u.id,lo.id,c.id,p.id,s.id,r.id,qr.id,q.id,a.id,sub.id,qs.id,aq.id";

async fn proficiency(pool: &PgPool, course: i64, account: i64) -> Result<Option<ResolvedProficiency>> {
    let mut contexts = vec![("Course", course)];
    contexts.extend(
        db::dev_keys_store::account_chain(pool, account)
            .await?
            .into_iter()
            .map(|id| ("Account", id)),
    );
    for (kind, id) in contexts {
        if let Some(row) = rubric::find_outcome_proficiency(pool, kind, id, true).await? {
            let ratings = rubric::proficiency_ratings(pool, row.id).await?;
            return Ok(Some(ResolvedProficiency { row, ratings }));
        }
    }
    Ok(None)
}

pub(super) async fn report(
    pool: &PgPool,
    account: i64,
    root: i64,
    results: bool,
    scales: bool,
    term: Option<i64>,
    format: impl Fn(Option<NaiveDateTime>) -> String,
) -> Result<(String, i64)> {
    let mut csv = String::from("student name,student id,student sis id,");
    csv.push_str(if results {
        "assessment title,assessment id,assessment type,"
    } else {
        "assignment title,assignment id,"
    });
    csv.push_str("submission date,submission score,learning outcome name,learning outcome id,attempt,outcome score,");
    if results {
        csv.push_str("assessment question,assessment question id,")
    }
    csv.push_str("course name,course id,course sis id,section name,section id,section sis id,assignment url,learning outcome friendly name,learning outcome points possible,learning outcome mastery score,learning outcome mastered,learning outcome rating,learning outcome rating points,learning outcome group title,learning outcome group id,account id,account name,enrollment state\n");
    let records = sqlx::query(if results { RESULTS } else { MAP })
        .bind(root)
        .bind(account)
        .bind(term)
        .fetch_all(pool)
        .await?;
    if records.is_empty() {
        csv.push_str("No outcomes found\n");
        return Ok((csv, 0));
    }
    let host = db::auth_admin_rows::active_account_domain_hosts(pool, root)
        .await
        .into_iter()
        .next()
        .or_else(|| std::env::var("CANVAS_HOST").ok())
        .ok_or("no account domain")?;
    for r in &records {
        let course: i64 = r.try_get("course")?;
        let mut criterion =
            OutcomeCriterion::from_yaml(r.try_get("data")?).map_err(|e| format!("outcome criterion: {e:?}"))?;
        if scales && let Some(p) = proficiency(pool, course, r.try_get("account")?).await? {
            criterion.ratings = p.ratings_as_outcome_ratings();
            criterion.points_possible = p.points_possible();
            criterion.mastery_points = p.mastery_points();
        }
        let possible: Option<f64> = r.try_get("possible")?;
        let raw: Option<f64> = r.try_get("score")?;
        let percent = r
            .try_get::<Option<f64>, _>("percent")?
            .or_else(|| raw.zip(possible).map(|(s, p)| s / p));
        let score = percent.zip(criterion.points_possible).map(|(p, m)| {
            p * if m == 0. {
                criterion.mastery_points.unwrap_or_default()
            } else {
                m
            }
        });
        let rating = criterion
            .ratings
            .iter()
            .filter(|v| score.is_some_and(|s| s >= v.points))
            .max_by(|a, b| a.points.total_cmp(&b.points));
        let hidden = r.try_get::<Option<bool>, _>("hide_points")?.unwrap_or(false);
        let points = |v: Option<f64>| v.filter(|_| !hidden).map(|x| x.to_string());
        let mut fields: Vec<Option<String>> = r.try_get(0)?;
        fields.extend([
            Some(format(r.try_get("submitted")?)),
            r.try_get::<Option<f64>, _>("submitted_score")?.map(|n| n.to_string()),
            r.try_get("short_description")?,
            Some(r.try_get::<i64, _>("outcome")?.to_string()),
            r.try_get("attempt")?,
            points(raw),
        ]);
        if results {
            fields.extend([r.try_get::<Option<String>, _>("question")?, r.try_get("question_id")?]);
        }
        let mut context: Vec<Option<String>> = r.try_get("context_fields")?;
        let assignment = r
            .try_get::<Option<i64>, _>("assignment")?
            .map(|id| id.to_string())
            .unwrap_or_default();
        context[6] = Some(format!("https://{host}/courses/{course}/assignments/{assignment}"));
        fields.extend(context);
        fields.extend([
            points(if scales && !r.try_get::<bool, _>("quiz")? {
                criterion.points_possible
            } else {
                possible
            }),
            points(criterion.mastery_points),
            r.try_get::<Option<bool>, _>("mastery")?
                .map(|v| u8::from(v).to_string()),
            rating.map(|v| v.description.clone()),
            points(rating.map(|v| v.points)),
        ]);
        fields.extend(r.try_get::<Vec<Option<String>>, _>("account_fields")?);
        row(
            &mut csv,
            &fields
                .iter()
                .map(|v| v.as_deref().unwrap_or_default())
                .collect::<Vec<_>>(),
        );
    }
    Ok((csv, records.len() as i64))
}
