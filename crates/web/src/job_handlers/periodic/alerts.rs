//! Alerts::DelayedAlertSender. Root accounts opt in. Alert criteria apply
//! to each student, while teacher recipients depend on section visibility.
use super::{Call, Env, JobError};
use canvas_core::yaml::{self, Value as Y};
use canvas_db::notify_store as ns;
use canvas_jobs::{
    queue::{Strand, priority},
    ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R},
};
use canvas_web_core::{
    ctx::{Clock, Ctx},
    notifications as mail,
    redirect::html_escape,
    routes::auth::redis_client::RedisClient,
};
use chrono::NaiveDateTime;

pub(super) async fn run(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if call.method == "evaluate_courses" {
        let [R::Array(ids)] = call.args.as_slice() else {
            return Err(JobError::new("Expected course list"));
        };
        for id in ids {
            if let R::Int(id) = id {
                evaluate(env, *id).await?
            }
        }
        return Ok(());
    }
    let roots: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id,settings FROM accounts WHERE root_account_id=0 AND id<>0 AND workflow_state<>'deleted' ORDER BY id",
    )
    .fetch_all(env.pool)
    .await?;
    for (root, raw) in roots {
        let settings = yaml::decode(raw.as_deref().unwrap_or("--- {}")).map_err(|e| JobError::new(e.ruby_message()))?;
        if settings.get("enable_alerts").and_then(Y::as_bool) != Some(true) {
            continue;
        }
        let mut last = 0i64;
        loop {
            let courses:Vec<i64>=sqlx::query_scalar("SELECT id FROM courses WHERE root_account_id=$1 AND workflow_state<>'deleted' AND id>$2 ORDER BY id LIMIT 200").bind(root).bind(last).fetch_all(env.pool).await?;
            let Some(&end) = courses.last() else { break };
            last = end;
            if env.local {
                for course in courses {
                    evaluate(env, course).await?
                }
            } else {
                let target = call.shard_id.unwrap_or_default() * canvas_core::id::IDS_PER_SHARD + root;
                let job = RubyJob::PerformableMethod(
                    PerformableMethod::on_class("Alerts::DelayedAlertSender", "evaluate_courses")
                        .arg(R::Array(courses.into_iter().map(R::Int).collect())),
                );
                let opts = RubyOptions {
                    priority: priority::LOW,
                    shard_id: call.shard_id,
                    strand: Strand::N("delayed_alert_sender_evaluate_courses".into(), Some(target.to_string())),
                    ..Default::default()
                };
                ruby::enqueue(&mut *env.pool.acquire().await?, &job, &opts, env.now())
                    .await
                    .map_err(|e| JobError::new(format!("{e:?}")))?;
            }
        }
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Alert {
    id: i64,
    context_type: String,
    context_id: i64,
    recipients: String,
    repetition: Option<i32>,
    updated_at: NaiveDateTime,
}

async fn evaluate(env: &Env<'_>, course: i64) -> Result<(), JobError> {
    let Some((root, start)) = sqlx::query_as::<_, (i64, NaiveDateTime)>(
        "SELECT root_account_id,COALESCE(start_at,created_at) FROM courses WHERE id=$1 AND workflow_state='available'",
    )
    .bind(course)
    .fetch_optional(env.pool)
    .await?
    else {
        return Ok(());
    };
    let alerts:Vec<Alert>=sqlx::query_as("WITH RECURSIVE chain(id) AS (SELECT account_id FROM courses WHERE id=$1 UNION SELECT parent_account_id FROM accounts JOIN chain USING(id) WHERE parent_account_id IS NOT NULL)
 SELECT id,context_type,context_id,recipients,repetition,updated_at FROM alerts WHERE context_type='Course' AND context_id=$1 OR context_type='Account' AND context_id IN (SELECT id FROM chain) ORDER BY context_type,id").bind(course).fetch_all(env.pool).await?;
    if alerts.is_empty() {
        return Ok(());
    }
    let teachers:Vec<(i64,i64,bool)>=sqlx::query_as("SELECT e.user_id,e.course_section_id,COALESCE(e.limit_privileges_to_course_section,false)
 FROM enrollments e JOIN enrollment_states s ON e.id=s.enrollment_id WHERE e.course_id=$1 AND e.type IN ('TeacherEnrollment','TaEnrollment')
 AND NOT s.restricted_access AND s.state IN ('active','invited','pending_active','pending_invited') ORDER BY e.id").bind(course).fetch_all(env.pool).await?;
    if teachers.is_empty() {
        return Ok(());
    }
    let all: Vec<_> = teachers.iter().map(|v| v.0).collect();
    let students:Vec<(i64,String,Vec<i64>)>=sqlx::query_as("SELECT u.id,COALESCE(u.name,''),array_agg(e.course_section_id) FROM enrollments e JOIN users u ON u.id=e.user_id WHERE e.course_id=$1 AND e.type='StudentEnrollment' AND e.workflow_state<>'deleted' GROUP BY u.id ORDER BY u.id").bind(course).fetch_all(env.pool).await?;
    let today = env.now().date().and_time(chrono::NaiveTime::MIN);
    for alert in alerts {
        let rules: Vec<(String, f64)> =
            sqlx::query_as("SELECT criterion_type,threshold FROM alert_criteria WHERE alert_id=$1 ORDER BY id")
                .bind(alert.id)
                .fetch_all(env.pool)
                .await?;
        let recipients = yaml::decode(&alert.recipients).map_err(|e| JobError::new(e.ruby_message()))?;
        for (student, name, sections) in &students {
            let (count,first,last):(i64,Option<NaiveDateTime>,Option<NaiveDateTime>)=sqlx::query_as("SELECT count(*),min(submitted_at),GREATEST(
 (SELECT max(c.created_at) FROM submission_comments c JOIN submissions s ON s.id=c.submission_id WHERE s.course_id=$1 AND s.user_id=$2 AND c.author_id=ANY($3)),
 (SELECT max(m.created_at) FROM conversation_messages m JOIN conversation_participants p ON p.conversation_id=m.conversation_id WHERE p.user_id=$2 AND m.author_id=ANY($3) AND NOT m.generated))
 FROM submissions WHERE course_id=$1 AND user_id=$2 AND submission_type IS NOT NULL AND excused IS NOT TRUE AND
 (workflow_state='pending_review' OR workflow_state IN ('submitted','graded') AND (score IS NULL OR grade_matches_current_submission=false))").bind(course).bind(student).bind(&all).fetch_one(env.pool).await?;
            if !rules.iter().all(|(kind, n)| match kind.as_str() {
                "Interaction" => {
                    today.signed_duration_since(last.unwrap_or(start)).num_seconds() >= (*n as i64) * 86400
                }
                "UngradedTimespan" => {
                    first.is_some_and(|stamp| today.signed_duration_since(stamp).num_seconds() >= (*n as i64) * 86400)
                }
                "UngradedCount" => count >= *n as i64,
                _ => false,
            }) {
                continue;
            }
            let key = format!(
                "canvas:alerts:{}:{}:{}:{}",
                canvas_db::default_shard_id(env.pool).await?,
                alert.id,
                alert.updated_at.and_utc().timestamp_micros(),
                student
            );
            if let Ok(mut cache) = RedisClient::connect(env.local) {
                if let Some(sent) = cache.get(&key).ok().flatten().and_then(|s| s.parse::<i64>().ok())
                    && alert
                        .repetition
                        .is_none_or(|days| today.and_utc().timestamp() < sent + i64::from(days) * 86400)
                {
                    continue;
                }
                let _ = cache.cmd(&["SET", &key, &today.and_utc().timestamp().to_string()]);
            }
            let mut ids = vec![];
            for v in recipients.as_array().unwrap_or_default() {
                match v {
                    Y::Symbol(s) if s == "student" => ids.push(*student),
                    Y::Symbol(s) if s == "teachers" => {
                        ids.extend(teachers.iter().filter(|t| !t.2 || sections.contains(&t.1)).map(|t| t.0))
                    }
                    _ if alert.context_type == "Account" => {
                        let admins:Vec<i64>=sqlx::query_scalar("SELECT DISTINCT u.user_id FROM account_users u JOIN roles r ON r.id=u.role_id WHERE u.account_id=$1 AND u.workflow_state='active' AND (r.id=$2 OR r.name=$3) ORDER BY u.user_id").bind(alert.context_id).bind(v.get("role_id").and_then(Y::as_i64)).bind(v.as_str()).fetch_all(env.pool).await?;
                        ids.extend(admins)
                    }
                    _ => {}
                }
            }
            deliver(env, root, course, alert.id, *student, name, &ids, &rules).await?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn deliver(
    env: &Env<'_>,
    root: i64,
    course: i64,
    alert: i64,
    student: i64,
    name: &str,
    ids: &[i64],
    rules: &[(String, f64)],
) -> Result<(), JobError> {
    let Some(n) = ns::notification_by_name(env.pool, "Alert").await? else {
        return Ok(());
    };
    let now = env.now();
    let plan = ns::plan_for(env.pool, &n, ids, &[course], Some(root), None, Some(now)).await?;
    let account = canvas_db::accounts::find(env.pool, root)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let ctx = Ctx::for_service(super::super::app(), Clock::Frozen(now.and_utc()), account);
    let base = mail::base_url(&ctx);
    let url = format!("{base}/courses/{course}");
    let subject = format!("Alert: {name}");
    let from = mail::outgoing_email_default_name(env.pool, root)
        .await
        .map_err(|e| JobError::new(e.0))?;
    let render = |uid, summary| {
        let who = if uid == student { "you" } else { name };
        let what = if rules.len() == 1 {
            "condition has"
        } else {
            "conditions have"
        };
        let greeting = format!("An alert has been triggered for {who} because the following {what} been met:");
        let mut text = format!("\n{greeting}\n");
        let mut html = format!("\n<p>\n{}\n</p>\n\n", html_escape(&greeting));
        for (kind, n) in rules {
            let line = match (kind.as_str(), summary) {
                ("Interaction", true) => format!("No student/teacher interaction for {n:?} or more days"),
                ("Interaction", false) => format!("No student/teacher interaction for {n:?} days"),
                ("UngradedCount", true) => format!("{n:?} or more assignments have not been graded"),
                ("UngradedCount", false) => format!("{n:?} or more submissions have not been graded"),
                (_, true) => format!("One or more submissions have been left ungraded for {n:?} or more days"),
                (_, false) => format!("A submission has been left ungraded for {n:?} days"),
            };
            text.push_str(&format!("  {line}\n"));
            html.push_str(&format!("  <p><em style=\"color: #ff0000;\">{line}</em></p>\n"));
        }
        (text, html)
    };
    let footer = format!("<a href=\"{url}\">\n    You can view it here\n  </a>");
    let rendered: Vec<_> = plan
        .deliveries
        .iter()
        .map(|d| {
            let (text, html) = render(d.user_id, false);
            ns::Rendered {
                subject: subject.clone(),
                body: mail::with_footer(&base, &format!("{text}\n{url}\n")),
                html_body: mail::layout(&base, &html, Some(&footer)),
                url: Some(url.clone()),
                from_name: Some(from.clone()),
                reply_to_name: None,
            }
        })
        .collect();
    let mut summaries = vec![];
    let shard = canvas_db::default_shard_id(env.pool).await?;
    for s in &plan.summaries {
        summaries.push(ns::SummaryText {
            subject: subject.clone(),
            body: render(s.user_id, true).0,
            url: Some(url.clone()),
            send_at: mail::summary_send_at(s, shard, now).map_err(|e| JobError::new(e.0))?,
        });
    }
    ns::write_messages(
        env.pool,
        &n,
        &plan,
        "Alert",
        alert,
        Some(root),
        &rendered,
        &summaries,
        ("Alert", alert),
        now,
        ("Etc/UTC", now),
    )
    .await?;
    Ok(())
}
