//! Canvas assignment, classic quiz, and external New Quizzes results for the
//! two account-level outcome reports, including CSVWithI18n formatting.
use super::{Result, parameters::Parameters};
use canvas_db::{self as db, feature_flags::ContextRef, outcomes_rubrics_rows as rubric};
use canvas_flags::{Env, Target};
use canvas_jobs::chrono::{NaiveDateTime, Utc};
use canvas_web_core::{
    canvas_http, i18n,
    routes::{
        files::safe_domain::sign_hs512,
        outcomes_rubrics::common::{OutcomeCriterion, ResolvedProficiency},
    },
};
use serde_json::Value;
use sqlx::{PgPool, Row};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

const MAP: &str = "SELECT ARRAY[u.sortable_name,u.id::text,p.sis_user_id,a.title,a.id::text],
  sub.submitted_at submitted,sub.score::float8 submitted_score,lo.short_description,lo.id outcome,
  r.attempt::text,r.score::float8 score,r.possible::float8 possible,r.mastery,r.hide_points,
  NULL::float8 percent,NULL::text question,NULL::text question_id,false quiz,
  c.id course,acct.id account,a.id assignment,lo.data,u.id student_id,
  ARRAY[c.name,c.id::text,c.sis_source_id,s.name,s.id::text,s.sis_source_id,NULL,lo.display_name] context_fields,
  ARRAY[g.title,g.id::text,acct.id::text,acct.name,e.workflow_state] account_fields
 FROM pseudonyms p JOIN users u ON p.user_id=u.id JOIN (
    SELECT DISTINCT user_id,course_id,course_section_id,workflow_state FROM enrollments
    WHERE type='StudentEnrollment' AND root_account_id=$1 AND ($4 OR workflow_state<>'deleted')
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
   AND (r.id IS NULL OR (r.workflow_state<>'deleted' AND r.artifact_type IS NOT NULL AND r.artifact_type<>'Submission'))
   AND ($4 OR (p.workflow_state<>'deleted' AND c.workflow_state IN ('available','completed')))
   AND ($3::bigint IS NULL OR c.enrollment_term_id=$3) AND ($1=$2 OR EXISTS(SELECT FROM course_account_associations ca WHERE ca.account_id=$2
     AND ca.course_id=c.id AND ca.course_section_id IS NULL)) ORDER BY p.id";

fn results_sql(order_key: Option<&str>) -> String {
    let order = match order_key {
        Some("courses") => "c.id,u.id,lo.id",
        Some("outcomes") => "lo.id,u.id,c.id",
        _ => "u.id,lo.id,c.id",
    };
    format!(
        "SELECT DISTINCT ON ({order},p.id,s.id,r.id,qr.id,q.id,a.id,sub.id,qs.id,aq.id)
  ARRAY[u.sortable_name,u.id::text,p.sis_user_id,coalesce(q.title,a.title),coalesce(q.id,a.id)::text,
    CASE WHEN r.association_type IN ('Quiz','Quizzes::Quiz') THEN 'quiz' WHEN ct.content_type='Assignment' THEN 'assignment' END],
  coalesce(qs.finished_at,sub.submitted_at) submitted,coalesce(qs.score,sub.score)::float8 submitted_score,
  lo.short_description,lo.id outcome,coalesce(qr.attempt,r.attempt)::text attempt,coalesce(qr.score,r.score)::float8 score,
  coalesce(qr.possible,r.possible)::float8 possible,coalesce(qr.mastery,r.mastery) mastery,r.hide_points,r.percent::float8 percent,
  aq.name question,aq.id::text question_id,q.id IS NOT NULL quiz,c.id course,acct.id account,a.id assignment,lo.data,u.id student_id,
  ARRAY[c.name,c.id::text,c.sis_source_id,s.name,s.id::text,s.sis_source_id,NULL,lo.display_name] context_fields,
  ARRAY[g.title,g.id::text,acct.id::text,acct.name,e.workflow_state] account_fields
 FROM content_tags link JOIN learning_outcome_groups g ON g.id=link.associated_asset_id
   AND link.associated_asset_type='LearningOutcomeGroup'
 JOIN learning_outcomes lo ON lo.id=link.content_id AND link.content_type='LearningOutcome'
 JOIN learning_outcome_results r ON r.learning_outcome_id=lo.id JOIN content_tags ct ON ct.id=r.content_tag_id
 JOIN users u ON u.id=r.user_id JOIN pseudonyms p ON p.user_id=u.id JOIN courses c ON c.id=r.context_id
 JOIN accounts acct ON acct.id=c.account_id JOIN enrollments e ON e.type='StudentEnrollment' AND e.root_account_id=$1
   AND e.user_id=u.id AND e.course_id=c.id AND ($4 OR e.workflow_state<>'deleted')
 JOIN course_sections s ON e.course_section_id=s.id
 LEFT JOIN learning_outcome_question_results qr ON qr.learning_outcome_result_id=r.id
 LEFT JOIN quizzes q ON q.id=r.association_id AND r.association_type IN ('Quiz','Quizzes::Quiz')
 LEFT JOIN assignments a ON a.type='Assignment' AND ((a.id=ct.content_id AND ct.content_type='Assignment') OR a.id=q.assignment_id)
 LEFT JOIN submissions sub ON sub.assignment_id=a.id AND sub.user_id=u.id AND sub.workflow_state NOT IN ('deleted','unsubmitted')
 LEFT JOIN quiz_submissions qs ON qs.id=r.artifact_id AND r.artifact_type IN ('QuizSubmission','Quizzes::QuizSubmission')
 LEFT JOIN assessment_questions aq ON aq.id=qr.associated_asset_id AND qr.associated_asset_type='AssessmentQuestion'
 WHERE link.context_id=$2 AND link.context_type='Account' AND link.tag_type='learning_outcome_association'
   AND link.workflow_state<>'deleted' AND ct.workflow_state<>'deleted' AND r.workflow_state<>'deleted'
   AND r.artifact_type<>'Submission' AND ($4 OR (p.workflow_state<>'deleted' AND c.workflow_state IN ('available','completed')))
   AND ($3::bigint IS NULL OR c.enrollment_term_id=$3) AND ($1=$2 OR EXISTS(SELECT FROM course_account_associations ca WHERE ca.account_id=$2 AND ca.course_id=c.id
     AND ca.course_section_id IS NULL)) ORDER BY {order},p.id,s.id,r.id,qr.id,q.id,a.id,sub.id,qs.id,aq.id"
    )
}

fn csv_field_sep(field: &str, sep: char) -> String {
    if field.contains(sep) || field.contains('"') || field.contains('\n') || field.contains('\r') {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

fn write_csv_row(csv: &mut String, fields: &[&str], sep: char) {
    for (i, field) in fields.iter().enumerate() {
        if i > 0 {
            csv.push(sep);
        }
        csv.push_str(&csv_field_sep(field, sep));
    }
    csv.push('\n');
}

pub(super) fn default_host_from_domain_yml() -> Option<String> {
    let root = std::path::PathBuf::from(std::env::var_os("CANVAS_ROOT").unwrap_or_else(|| ".".into()));
    let path = root.join("config/domain.yml");
    let raw = std::fs::read_to_string(path).ok()?;
    let env = std::env::var("RAILS_ENV").unwrap_or_else(|_| "development".into());
    let parsed = canvas_core::yaml::decode(&raw).ok()?.as_json().ok()?;
    parsed[&env]["domain"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

async fn resolve_host(pool: &PgPool, root: i64) -> String {
    db::auth_admin_rows::active_account_domain_hosts(pool, root)
        .await
        .into_iter()
        .next()
        .or_else(|| std::env::var("CANVAS_HOST").ok().filter(|s| !s.is_empty()))
        .or_else(default_host_from_domain_yml)
        .unwrap_or_else(|| "localhost".to_owned())
}

async fn csv_i18n_options(
    pool: &PgPool,
    root: i64,
    user: i64,
    locale: &str,
    registry: &canvas_flags::Registry,
) -> Result<(char, bool)> {
    let env = Env {
        pool,
        registry,
        domain_root_account_id: Some(root),
        site_admin_id: db::accounts::special(pool, "site_admin").await?.map(|a| a.id),
        local: matches!(std::env::var("RAILS_ENV").as_deref(), Ok("test" | "development")),
    };
    let Some(target) = Target::load(&env, ContextRef::User(user))
        .await
        .map_err(|canvas_flags::EvalError::Db(e)| e)?
    else {
        return Ok((',', false));
    };
    let semi = env
        .feature_enabled(&target, "use_semi_colon_field_separators_in_gradebook_exports")
        .await
        .map_err(|canvas_flags::EvalError::Db(e)| e)?;
    let auto_sep = env
        .feature_enabled(&target, "autodetect_field_separators_for_gradebook_exports")
        .await
        .map_err(|canvas_flags::EvalError::Db(e)| e)?;
    let bom = env
        .feature_enabled(&target, "include_byte_order_mark_in_gradebook_exports")
        .await
        .map_err(|canvas_flags::EvalError::Db(e)| e)?;
    let sep = if semi {
        ';'
    } else if auto_sep && i18n::lookup(locale, "number.format.separator").as_deref() == Some(",") {
        ';'
    } else {
        ','
    };
    Ok((sep, bom))
}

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

fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

fn calc_percent(points: f64, possible: f64) -> f64 {
    if possible <= 0.0 {
        0.0
    } else {
        round4(points / possible)
    }
}

struct OutcomeRow {
    student_id: i64,
    outcome_id: i64,
    course_id: i64,
    account_id: i64,
    assignment_id: Option<i64>,
    is_quiz: bool,
    prefix: Vec<Option<String>>,
    submitted: Option<NaiveDateTime>,
    submitted_score: Option<f64>,
    short_description: Option<String>,
    attempt: Option<String>,
    score: Option<f64>,
    possible: Option<f64>,
    mastery: Option<bool>,
    hide_points: bool,
    percent: Option<f64>,
    question: Option<String>,
    question_id: Option<String>,
    lo_data: Option<String>,
    context_fields: Vec<Option<String>>,
    account_fields: Vec<Option<String>>,
}

impl OutcomeRow {
    fn sort_key(&self, order_key: Option<&str>) -> (i64, i64, i64) {
        match order_key {
            Some("courses") => (self.course_id, self.student_id, self.outcome_id),
            Some("outcomes") => (self.outcome_id, self.student_id, self.course_id),
            _ => (self.student_id, self.outcome_id, self.course_id),
        }
    }
}

fn extract_outcomes_provision(settings_yaml: Option<&str>) -> Option<(String, String, String)> {
    let raw = settings_yaml?;
    let val = canvas_core::yaml::decode(raw).ok()?.as_json().ok()?;
    let outcomes = val.get("provision")?.get("outcomes")?;
    let consumer_key = outcomes.get("consumer_key")?.as_str()?.to_owned();
    let jwt_secret = outcomes.get("jwt_secret")?.as_str()?.to_owned();
    let domain = outcomes.get("domain")?.as_str()?.to_owned();
    if consumer_key.is_empty() || jwt_secret.is_empty() || domain.is_empty() {
        return None;
    }
    Some((consumer_key, jwt_secret, domain))
}

fn os_protocol() -> String {
    std::env::var("OUTCOMES_SERVICE_PROTOCOL").unwrap_or_else(|_| {
        if std::env::var("RAILS_ENV").as_deref() == Ok("production") {
            "https".to_owned()
        } else {
            "http".to_owned()
        }
    })
}

async fn fetch_outcomes_service_results(
    domain: &str,
    consumer_key: &str,
    jwt_secret: &str,
    assignment_ids: &str,
    outcome_ids: &str,
) -> Result<Vec<Value>> {
    let exp = Utc::now().timestamp() + 86400;
    let claims = serde_json::json!({
        "host": domain,
        "consumer_key": consumer_key,
        "scope": "lmgb_results.show",
        "exp": exp,
        "associated_asset_id_list": assignment_ids,
        "associated_asset_type": "canvas.assignment.quizzes",
        "external_outcome_id_list": outcome_ids,
        "artifact_type": "quizzes.quiz",
    });
    let jwt = sign_hs512(&claims, jwt_secret.as_bytes());
    let protocol = os_protocol();
    let mut all = Vec::new();
    let mut page = 1usize;
    let per_page = 200usize;
    loop {
        let query = format!(
            "artifact_type=quizzes.quiz&associated_asset_id_list={}&associated_asset_type=canvas.assignment.quizzes&external_outcome_id_list={}&page={page}&per_page={per_page}",
            form_urlencoded::byte_serialize(assignment_ids.as_bytes()).collect::<String>(),
            form_urlencoded::byte_serialize(outcome_ids.as_bytes()).collect::<String>(),
        );
        let url = format!("{protocol}://{domain}/api/authoritative_results?{query}");
        let mut last_err = None;
        let mut resp_opt = None;
        for _ in 0..3 {
            match canvas_http::send_with_headers(
                "GET",
                &url,
                &[("Authorization", jwt.as_str())],
                b"",
                Duration::from_secs(30),
            )
            .await
            {
                Ok(r) => {
                    resp_opt = Some(r);
                    break;
                }
                Err(e) => last_err = Some(format!("{e:?}")),
            }
        }
        let resp = resp_opt.ok_or_else(|| format!("Outcomes Service request failed: {}", last_err.unwrap_or_default()))?;
        if !(200..300).contains(&resp.status) {
            return Err(format!(
                "Outcomes Service returned HTTP {}: {}",
                resp.status,
                String::from_utf8_lossy(&resp.body)
            )
            .into());
        }
        let hdr_per_page = resp
            .header("per-page")
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(per_page);
        let hdr_total = resp
            .header("total")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        let total_pages = if hdr_total == 0 {
            1
        } else {
            hdr_total.div_ceil(hdr_per_page)
        };
        let parsed: Value = serde_json::from_slice(&resp.body)?;
        if let Some(items) = parsed.get("results").and_then(Value::as_array) {
            all.extend(items.iter().cloned());
        }
        if page >= total_pages {
            break;
        }
        page += 1;
    }
    Ok(all)
}

#[derive(Clone)]
struct NqMeta {
    lo_name: Option<String>,
    lo_id: i64,
    lo_display_name: Option<String>,
    lo_data: Option<String>,
    group_title: Option<String>,
    group_id: i64,
    course_name: Option<String>,
    course_id: i64,
    course_sis: Option<String>,
    assignment_id: i64,
    assignment_title: Option<String>,
    account_id: i64,
    account_name: Option<String>,
}

async fn outcomes_new_quiz_scope(
    pool: &PgPool,
    account: i64,
    root: i64,
    scales: bool,
    registry: &canvas_flags::Registry,
    params: &Parameters,
) -> Result<Vec<OutcomeRow>> {
    let flag_env = Env {
        pool,
        registry,
        domain_root_account_id: Some(root),
        site_admin_id: db::accounts::special(pool, "site_admin").await?.map(|a| a.id),
        local: matches!(std::env::var("RAILS_ENV").as_deref(), Ok("test" | "development")),
    };
    let Some(acct_target) = Target::load(&flag_env, ContextRef::Account(account))
        .await
        .map_err(|canvas_flags::EvalError::Db(e)| e)?
    else {
        return Ok(vec![]);
    };
    if !flag_env
        .feature_enabled(&acct_target, "outcome_service_results_to_canvas")
        .await
        .map_err(|canvas_flags::EvalError::Db(e)| e)?
    {
        return Ok(vec![]);
    }
    let root_row = db::accounts_rows::find_account(pool, root).await?;
    let Some((consumer_key, jwt_secret, domain)) =
        extract_outcomes_provision(root_row.as_ref().and_then(|a| a.settings.as_deref()))
    else {
        return Ok(vec![]);
    };
    let include_deleted = params.enabled("include_deleted");
    let rows = sqlx::query(
        "SELECT DISTINCT ON (lo.id, c.id, a.id)
           lo.short_description, lo.id lo_id, lo.display_name, lo.data lo_data,
           g.title g_title, g.id g_id, c.name c_name, c.id c_id, c.sis_source_id c_sis,
           a.id a_id, a.title a_title, acct.id acct_id, acct.name acct_name
         FROM content_tags link
         JOIN learning_outcomes lo ON lo.id = link.content_id AND link.content_type = 'LearningOutcome'
         JOIN learning_outcome_groups g ON g.id = link.associated_asset_id AND link.associated_asset_type = 'LearningOutcomeGroup'
         JOIN content_tags cct ON cct.content_id = link.content_id AND cct.context_type = 'Course'
         JOIN courses c ON cct.context_id = c.id
         JOIN accounts acct ON acct.id = c.account_id
         JOIN assignments a ON a.context_id = c.id AND a.context_type = 'Course'
           AND a.submission_types = 'external_tool' AND a.workflow_state <> 'deleted'
         WHERE link.context_id = $2 AND link.context_type = 'Account'
           AND link.tag_type = 'learning_outcome_association' AND link.workflow_state <> 'deleted'
           AND ($4 OR c.workflow_state IN ('available', 'completed'))
           AND ($3::bigint IS NULL OR c.enrollment_term_id = $3)
           AND ($1 = $2 OR EXISTS(SELECT FROM course_account_associations ca WHERE ca.account_id = $2
             AND ca.course_id = c.id AND ca.course_section_id IS NULL))
         ORDER BY lo.id, c.id, a.id",
    )
    .bind(root)
    .bind(account)
    .bind(params.term)
    .bind(include_deleted)
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        return Ok(vec![]);
    }

    let mut courses: BTreeMap<i64, (BTreeSet<i64>, BTreeSet<i64>)> = BTreeMap::new();
    let mut assignments: HashMap<i64, NqMeta> = HashMap::new();
    let mut outcomes: HashMap<i64, NqMeta> = HashMap::new();
    for r in rows {
        let meta = NqMeta {
            lo_name: r.try_get("short_description")?,
            lo_id: r.try_get("lo_id")?,
            lo_display_name: r.try_get("display_name")?,
            lo_data: r.try_get("lo_data")?,
            group_title: r.try_get("g_title")?,
            group_id: r.try_get("g_id")?,
            course_name: r.try_get("c_name")?,
            course_id: r.try_get("c_id")?,
            course_sis: r.try_get("c_sis")?,
            assignment_id: r.try_get("a_id")?,
            assignment_title: r.try_get("a_title")?,
            account_id: r.try_get("acct_id")?,
            account_name: r.try_get("acct_name")?,
        };
        let entry = courses.entry(meta.course_id).or_default();
        entry.0.insert(meta.assignment_id);
        entry.1.insert(meta.lo_id);
        assignments.insert(meta.assignment_id, meta.clone());
        outcomes.insert(meta.lo_id, meta);
    }

    // Deduplicate OS results per (course_id, assignment_id, outcome_id, user_uuid) keeping latest submitted_at
    let mut latest_by_key: BTreeMap<(i64, i64, i64, String), (String, Value)> = BTreeMap::new();
    for (course_id, (a_ids, o_ids)) in courses {
        let Some(course_target) = Target::load(&flag_env, ContextRef::Course(course_id))
            .await
            .map_err(|canvas_flags::EvalError::Db(e)| e)?
        else {
            continue;
        };
        if !flag_env
            .feature_enabled(&course_target, "outcome_service_results_to_canvas")
            .await
            .map_err(|canvas_flags::EvalError::Db(e)| e)?
        {
            continue;
        }
        let a_list = a_ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let o_list = o_ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let os_results =
            fetch_outcomes_service_results(&domain, &consumer_key, &jwt_secret, &a_list, &o_list).await?;
        for res in os_results {
            let Some(aid) = res
                .get("associated_asset_id")
                .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            else {
                continue;
            };
            let Some(oid) = res
                .get("external_outcome_id")
                .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            else {
                continue;
            };
            let Some(uuid) = res.get("user_uuid").and_then(Value::as_str).map(str::to_owned) else {
                continue;
            };
            let sub_at = res
                .get("submitted_at")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let key = (course_id, aid, oid, uuid);
            match latest_by_key.get(&key) {
                Some((prev_at, _)) if sub_at <= *prev_at => {}
                _ => {
                    latest_by_key.insert(key, (sub_at, res));
                }
            }
        }
    }

    let mut out = Vec::new();
    for ((course_id, aid, oid, user_uuid), (_, res)) in latest_by_key {
        let Some(asgn) = assignments.get(&aid) else { continue };
        let Some(outcome) = outcomes.get(&oid) else { continue };
        let students = sqlx::query(
            "SELECT DISTINCT ON (u.id, p.id, s.id)
               u.sortable_name, p.user_id student_id, p.sis_user_id,
               subs.submitted_at, subs.score::float8 sub_score,
               s.name s_name, s.id s_id, s.sis_source_id s_sis, e.workflow_state e_state
             FROM users u
             JOIN enrollments e ON e.type='StudentEnrollment' AND e.root_account_id=$1
               AND e.course_id=$2 AND e.user_id=u.id AND ($5 OR e.workflow_state<>'deleted')
             JOIN pseudonyms p ON p.user_id=u.id AND ($5 OR p.workflow_state<>'deleted')
             JOIN course_sections s ON e.course_section_id=s.id
             LEFT JOIN submissions subs ON subs.assignment_id=$3 AND subs.user_id=u.id
               AND subs.workflow_state NOT IN ('deleted','unsubmitted')
             WHERE u.uuid=$4
             ORDER BY u.id, p.id, s.id",
        )
        .bind(root)
        .bind(course_id)
        .bind(aid)
        .bind(&user_uuid)
        .bind(include_deleted)
        .fetch_all(pool)
        .await?;

        if students.is_empty() {
            continue;
        }

        let mut criterion =
            OutcomeCriterion::from_yaml(outcome.lo_data.as_deref()).map_err(|e| format!("outcome criterion: {e:?}"))?;
        if scales && let Some(p) = proficiency(pool, course_id, asgn.account_id).await? {
            criterion.ratings = p.ratings_as_outcome_ratings();
            criterion.points_possible = p.points_possible();
            criterion.mastery_points = p.mastery_points();
        }
        let mastery_threshold = calc_percent(
            criterion.mastery_points.unwrap_or(0.0),
            criterion.points_possible.unwrap_or(0.0),
        );

        let possible = res
            .get("points_possible")
            .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(0.0);
        let score = res
            .get("points")
            .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
        let total_percent = calc_percent(score.unwrap_or(0.0), possible);
        let base_mastery = total_percent >= mastery_threshold;

        let attempts = res.get("attempts").and_then(Value::as_array);
        let attempt_count = attempts.map(|a| a.len()).unwrap_or(0);
        let latest_attempt = attempts.and_then(|arr| {
            arr.iter().max_by(|a, b| {
                let ka = a
                    .get("submitted_at")
                    .and_then(Value::as_str)
                    .or_else(|| a.get("created_at").and_then(Value::as_str))
                    .unwrap_or("");
                let kb = b
                    .get("submitted_at")
                    .and_then(Value::as_str)
                    .or_else(|| b.get("created_at").and_then(Value::as_str))
                    .unwrap_or("");
                ka.cmp(kb)
            })
        });
        let metadata_val: Option<Value> = latest_attempt.and_then(|a| {
            let m = a.get("metadata")?;
            if m.is_null() {
                None
            } else if let Some(s) = m.as_str() {
                serde_json::from_str(s).ok()
            } else {
                Some(m.clone())
            }
        });
        let question_metadata: Option<Vec<Value>> = metadata_val
            .as_ref()
            .and_then(|m| m.get("question_metadata"))
            .and_then(Value::as_array)
            .filter(|arr| !arr.is_empty())
            .cloned();

        for s in students {
            let student_id: i64 = s.try_get("student_id")?;
            let prefix = vec![
                s.try_get("sortable_name")?,
                Some(student_id.to_string()),
                s.try_get("sis_user_id")?,
                asgn.assignment_title.clone(),
                Some(aid.to_string()),
                Some("quiz".to_owned()),
            ];
            let submitted: Option<NaiveDateTime> = s.try_get("submitted_at")?;
            let submitted_score: Option<f64> = s.try_get("sub_score")?;
            let context_fields = vec![
                asgn.course_name.clone(),
                Some(course_id.to_string()),
                asgn.course_sis.clone(),
                s.try_get("s_name")?,
                Some(s.try_get::<i64, _>("s_id")?.to_string()),
                s.try_get("s_sis")?,
                None,
                outcome.lo_display_name.clone(),
            ];
            let account_fields = vec![
                outcome.group_title.clone(),
                Some(outcome.group_id.to_string()),
                Some(asgn.account_id.to_string()),
                asgn.account_name.clone(),
                s.try_get("e_state")?,
            ];

            if let Some(questions) = &question_metadata {
                for q in questions {
                    let q_possible = q
                        .get("points_possible")
                        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                        .unwrap_or(0.0);
                    let q_score = q
                        .get("points")
                        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
                    let q_mastery = q_score.map(|sc| calc_percent(sc, q_possible) >= mastery_threshold);
                    let q_id = q.get("quiz_item_id").and_then(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .or_else(|| v.as_i64().map(|n| n.to_string()))
                    });
                    let q_title = q.get("quiz_item_title").and_then(Value::as_str).map(str::to_owned);
                    out.push(OutcomeRow {
                        student_id,
                        outcome_id: oid,
                        course_id,
                        account_id: asgn.account_id,
                        assignment_id: Some(aid),
                        is_quiz: true,
                        prefix: prefix.clone(),
                        submitted,
                        submitted_score,
                        short_description: outcome.lo_name.clone(),
                        attempt: Some(attempt_count.to_string()),
                        score: q_score,
                        possible: Some(q_possible),
                        mastery: q_mastery,
                        hide_points: false,
                        percent: Some(total_percent),
                        question: q_title,
                        question_id: q_id,
                        lo_data: outcome.lo_data.clone(),
                        context_fields: context_fields.clone(),
                        account_fields: account_fields.clone(),
                    });
                }
            } else {
                let eff_attempt = if attempt_count == 0 { 1 } else { attempt_count };
                out.push(OutcomeRow {
                    student_id,
                    outcome_id: oid,
                    course_id,
                    account_id: asgn.account_id,
                    assignment_id: Some(aid),
                    is_quiz: true,
                    prefix,
                    submitted,
                    submitted_score,
                    short_description: outcome.lo_name.clone(),
                    attempt: Some(eff_attempt.to_string()),
                    score,
                    possible: Some(possible),
                    mastery: Some(base_mastery),
                    hide_points: false,
                    percent: Some(total_percent),
                    question: None,
                    question_id: None,
                    lo_data: outcome.lo_data.clone(),
                    context_fields,
                    account_fields,
                });
            }
        }
    }

    let order_key = params.order();
    out.sort_by_key(|r| r.sort_key(order_key));
    Ok(out)
}

fn format_float(v: f64) -> String {
    if v.fract() == 0.0 && v.is_finite() {
        format!("{v:.1}")
    } else {
        v.to_string()
    }
}

pub(super) async fn report(
    pool: &PgPool,
    account: i64,
    root: i64,
    user: i64,
    results: bool,
    scales: bool,
    registry: &canvas_flags::Registry,
    params: &Parameters,
    format: impl Fn(Option<NaiveDateTime>) -> String,
) -> Result<(String, i64)> {
    let (sep, bom) = csv_i18n_options(pool, root, user, &params.locale, registry).await?;
    let mut csv = String::new();
    if bom {
        csv.push('\u{FEFF}');
    }
    let mut header_fields = vec!["student name", "student id", "student sis id"];
    if results {
        header_fields.extend(["assessment title", "assessment id", "assessment type"]);
    } else {
        header_fields.extend(["assignment title", "assignment id"]);
    }
    header_fields.extend([
        "submission date",
        "submission score",
        "learning outcome name",
        "learning outcome id",
        "attempt",
        "outcome score",
    ]);
    if results {
        header_fields.extend(["assessment question", "assessment question id"]);
    }
    header_fields.extend([
        "course name",
        "course id",
        "course sis id",
        "section name",
        "section id",
        "section sis id",
        "assignment url",
        "learning outcome friendly name",
        "learning outcome points possible",
        "learning outcome mastery score",
        "learning outcome mastered",
        "learning outcome rating",
        "learning outcome rating points",
        "learning outcome group title",
        "learning outcome group id",
        "account id",
        "account name",
        "enrollment state",
    ]);
    write_csv_row(&mut csv, &header_fields, sep);

    let order_key = params.order();
    let sql = if results {
        results_sql(order_key)
    } else {
        MAP.to_owned()
    };
    let records = sqlx::query(&sql)
        .bind(root)
        .bind(account)
        .bind(params.term)
        .bind(params.enabled("include_deleted"))
        .fetch_all(pool)
        .await?;

    let mut canvas_rows = Vec::with_capacity(records.len());
    for r in records {
        canvas_rows.push(OutcomeRow {
            student_id: r.try_get("student_id")?,
            outcome_id: r.try_get("outcome")?,
            course_id: r.try_get("course")?,
            account_id: r.try_get("account")?,
            assignment_id: r.try_get("assignment")?,
            is_quiz: r.try_get("quiz")?,
            prefix: r.try_get(0)?,
            submitted: r.try_get("submitted")?,
            submitted_score: r.try_get("submitted_score")?,
            short_description: r.try_get("short_description")?,
            attempt: r.try_get("attempt")?,
            score: r.try_get("score")?,
            possible: r.try_get("possible")?,
            mastery: r.try_get("mastery")?,
            hide_points: r.try_get::<Option<bool>, _>("hide_points")?.unwrap_or(false),
            percent: r.try_get("percent")?,
            question: r.try_get("question")?,
            question_id: r.try_get("question_id")?,
            lo_data: r.try_get("data")?,
            context_fields: r.try_get("context_fields")?,
            account_fields: r.try_get("account_fields")?,
        });
    }

    let os_rows = if results {
        outcomes_new_quiz_scope(pool, account, root, scales, registry, params).await?
    } else {
        vec![]
    };

    let total = (canvas_rows.len() + os_rows.len()) as i64;
    if total == 0 {
        write_csv_row(&mut csv, &["No outcomes found"], sep);
        return Ok((csv, 0));
    }

    let host = resolve_host(pool, root).await;

    // Merge Canvas rows and New Quizzes rows preserving Rails canvas_next? tie-breaking (Canvas first on tie)
    let mut merged = Vec::with_capacity(canvas_rows.len() + os_rows.len());
    let mut os_iter = os_rows.into_iter().peekable();
    for c_row in canvas_rows {
        let c_key = c_row.sort_key(order_key);
        while let Some(os_row) = os_iter.peek() {
            if c_key <= os_row.sort_key(order_key) {
                break;
            }
            merged.push(os_iter.next().unwrap());
        }
        merged.push(c_row);
    }
    merged.extend(os_iter);

    for r in merged {
        let mut criterion =
            OutcomeCriterion::from_yaml(r.lo_data.as_deref()).map_err(|e| format!("outcome criterion: {e:?}"))?;
        if scales && let Some(p) = proficiency(pool, r.course_id, r.account_id).await? {
            criterion.ratings = p.ratings_as_outcome_ratings();
            criterion.points_possible = p.points_possible();
            criterion.mastery_points = p.mastery_points();
        }
        let percent = r
            .percent
            .or_else(|| r.score.zip(r.possible).map(|(s, p)| s / p));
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
        let points = |v: Option<f64>| v.filter(|_| !r.hide_points).map(format_float);
        let mut fields = r.prefix;
        fields.extend([
            Some(format(r.submitted)),
            r.submitted_score.map(format_float),
            r.short_description,
            Some(r.outcome_id.to_string()),
            r.attempt,
            points(r.score),
        ]);
        if results {
            fields.extend([r.question, r.question_id]);
        }
        let mut context = r.context_fields;
        let assignment = r.assignment_id.map(|id| id.to_string()).unwrap_or_default();
        context[6] = Some(format!(
            "https://{host}/courses/{}/assignments/{assignment}",
            r.course_id
        ));
        fields.extend(context);
        fields.extend([
            points(if scales && !r.is_quiz {
                criterion.points_possible
            } else {
                r.possible
            }),
            points(criterion.mastery_points),
            r.mastery.map(|v| u8::from(v).to_string()),
            rating.map(|v| v.description.clone()),
            points(rating.map(|v| v.points)),
        ]);
        fields.extend(r.account_fields);
        write_csv_row(
            &mut csv,
            &fields
                .iter()
                .map(|v| v.as_deref().unwrap_or_default())
                .collect::<Vec<_>>(),
            sep,
        );
    }
    Ok((csv, total))
}
