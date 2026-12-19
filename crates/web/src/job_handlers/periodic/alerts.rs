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
    i18n,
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
            // `[alert, user_id].cache_key` under RedisCacheStore's `rails80:` namespace.
            let key = format!("rails80:alerts/{}-{}/{student}", alert.id, alert.updated_at.format("%Y%m%d%H%M%S%6f"));
            if rails_cache_redis(env).await
                && let Ok(mut cache) = RedisClient::connect(env.local)
            {
                if let Some(sent) = cache.get_bytes(&key).ok().flatten().and_then(|e| last_sent(&e))
                    && alert.repetition.is_none_or(|days| today < sent + chrono::Duration::days(i64::from(days)))
                {
                    continue;
                }
                let _ = cache.cmd_bytes(&[b"SET", key.as_bytes(), &last_sent_entry(today)]);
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
            deliver(env, root, course, alert.id, *student, name, &ids, &rules, (&alert.context_type, alert.context_id)).await?;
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
    context: (&str, i64),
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
    let from = mail::outgoing_email_default_name(env.pool, root)
        .await
        .map_err(|e| JobError::new(e.0))?;
    // infer_locale(user:, context: alert.context)
    let (context_locale, account_locale) = match context {
        ("Course", id) => ns::course_default_locale(env.pool, id).await?,
        (_, id) => (None, account_default_locale(env.pool, id).await?),
    };
    let locale_of = |uid: i64| {
        mail::infer_course_locale(
            context_locale.as_deref(),
            plan.user_locales.get(&uid).map(String::as_str),
            account_locale.as_deref(),
        )
        .to_owned()
    };
    // app/messages/alert.{email,email.html,summary}.erb
    let render = |uid: i64, locale: &str, scope: &str| {
        let key = |k: &str| format!("messages.alert.{scope}.{k}");
        let subject = i18n::t(locale, &key("subject"), "Alert: %{user_name}", &[("user_name", name)]);
        let greeting = if uid == student {
            i18n::t_count(
                locale,
                &key("body_student"),
                "An alert has been triggered for you because the following condition has been met:",
                "An alert has been triggered for you because the following conditions have been met:",
                rules.len() as i64,
                &[],
            )
        } else {
            i18n::t_count(
                locale,
                &key("body"),
                "An alert has been triggered for %{student} because the following condition has been met:",
                "An alert has been triggered for %{student} because the following conditions have been met:",
                rules.len() as i64,
                &[("student", name)],
            )
        };
        let lines: Vec<String> = rules
            .iter()
            .map(|(kind, n)| {
                let count = number(locale, *n);
                // The summary passes n(threshold), a String, as :count, which
                // always picks the plural form.
                let (k, default) = match (kind.as_str(), scope) {
                    ("Interaction", "summary") => ("interaction_description.other", "No student/teacher interaction for %{count} or more days"),
                    ("Interaction", _) => ("interaction_description", "No student/teacher interaction for %{count} days"),
                    ("UngradedCount", "summary") => ("ungraded_count_description.other", "%{count} or more assignments have not been graded"),
                    ("UngradedCount", _) => ("ungraded_count_description", "%{count} or more submissions have not been graded"),
                    (_, "summary") => ("ungraded_timespan_description.other", "One or more submissions have been left ungraded for %{count} or more days"),
                    _ => ("ungraded_timespan_description", "A submission has been left ungraded for %{count} days"),
                };
                i18n::t(locale, &key(k), default, &[("count", &count)])
            })
            .collect();
        (subject, greeting, lines)
    };
    let text = |uid: i64, locale: &str, scope: &str| {
        let (subject, greeting, lines) = render(uid, locale, scope);
        let mut body = format!("\n{greeting}\n");
        for line in lines {
            body.push_str(&format!("  {line}\n"));
        }
        (subject, body)
    };
    let rendered: Vec<_> = plan
        .deliveries
        .iter()
        .map(|d| {
            let locale = locale_of(d.user_id);
            let (subject, body) = text(d.user_id, &locale, "email");
            let (_, greeting, lines) = render(d.user_id, &locale, "email.html");
            let mut html = format!("\n<p>\n{}\n</p>\n\n", html_escape(&greeting));
            for line in lines {
                html.push_str(&format!("  <p><em style=\"color: #ff0000;\">{}</em></p>\n", html_escape(&line)));
            }
            let view = i18n::t(&locale, "messages.alert.email.html.view_here", "You can view it here", &[]);
            let footer = format!("<a href=\"{url}\">\n    {}\n  </a>", html_escape(&view));
            ns::Rendered {
                subject,
                body: mail::with_footer_loc(&base, &locale, &format!("{body}\n{url}\n")),
                html_body: mail::layout_loc(&base, &locale, &html, Some(&footer)),
                url: Some(url.clone()),
                from_name: Some(from.clone()),
                reply_to_name: None,
            }
        })
        .collect();
    let mut summaries = vec![];
    let shard = env.current_shard_id().await?;
    for s in &plan.summaries {
        let (subject, body) = text(s.user_id, &locale_of(s.user_id), "summary");
        summaries.push(ns::SummaryText {
            subject,
            body,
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

/// `Account.recursive_default_locale_for_id`.
async fn account_default_locale(pool: &sqlx::PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain AS (
           SELECT id, parent_account_id, default_locale, 0 AS depth FROM accounts WHERE id = $1
           UNION ALL SELECT a.id, a.parent_account_id, a.default_locale, c.depth + 1 FROM accounts a
           JOIN chain c ON a.id = c.parent_account_id WHERE c.depth < 32)
         SELECT default_locale FROM chain WHERE default_locale <> '' ORDER BY depth LIMIT 1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `n(number)`: `ActiveSupport::NumberHelper.number_to_delimited` of a
/// Float in `locale`.
fn number(locale: &str, n: f64) -> String {
    let raw = format!("{n:?}");
    let (int, frac) = raw.split_once('.').unwrap_or((&raw, ""));
    let (sign, digits) = int.strip_prefix('-').map_or(("", int), |d| ("-", d));
    let delimiter = i18n::lookup(locale, "number.format.delimiter").unwrap_or_else(|| ",".into());
    let mut out = String::from(sign);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push_str(&delimiter);
        }
        out.push(c);
    }
    if !frac.is_empty() {
        out.push_str(&i18n::lookup(locale, "number.format.separator").unwrap_or_else(|| ".".into()));
        out.push_str(frac);
    }
    out
}

/// Whether `Rails.cache` remembers the last send. `config/initializers/cache_store.rb`
/// takes `Canvas.cache_store_config_for(Rails.env)` (Consul's `cache_store.yml`,
/// else the yml section, else the failsafe copy) and falls back to `:null_store`,
/// which never remembers anything, when neither names a store.
async fn rails_cache_redis(env: &Env<'_>) -> bool {
    use canvas_web_core::{dynamic_settings, routes::auth::otp_mail::config_file};
    use yaml_rust2::{Yaml, YamlLoader};
    let consul = dynamic_settings::find(None)
        .tree("private")
        .get_failsafe(Some(env.pool), env.local, "cache_store.yml")
        .await
        .and_then(|raw| YamlLoader::load_from_str(&raw).ok()?.into_iter().next())
        .filter(|y| matches!(y, Yaml::Hash(h) if !h.is_empty()));
    let config = consul.or_else(|| config_file("cache_store"));
    let store = config.as_ref().and_then(|c| c["cache_store"].as_str().map(str::to_owned));
    matches!(store.as_deref(), Some("redis_cache_store" | "ha_store" | "zonal_redis_cache_store"))
}

/// `Rails.cache.write(key, today)`: a `Marshal70WithFallback` entry (mark byte,
/// then `Marshal.dump([value])`, as `Entry#pack` drops a nil expiry) of a UTC
/// `ActiveSupport::TimeWithZone`, which dumps `[utc, "UTC", time]`.
fn last_sent_entry(at: NaiveDateTime) -> Vec<u8> {
    use chrono::{Datelike, Timelike};
    let p = 1u32 << 31
        | 1 << 30
        | (at.year() as u32 - 1900) << 14
        | at.month0() << 10
        | at.day() << 5
        | at.hour();
    let s = at.minute() << 26 | at.second() << 20 | at.and_utc().timestamp_subsec_micros();
    let packed = [p.to_le_bytes(), s.to_le_bytes()].concat();
    [
        TWZ_HEAD,
        &packed,
        b"\x06:\tzoneI\"\x08UTC\x06:\x06EFI\"\x08UTC\x06;\x08TIu;\x06\r",
        &packed,
        b"\x06;\x07@\x08",
    ]
    .concat()
}

const TWZ_HEAD: &[u8] = b"\x00\x04\x08[\x06U: ActiveSupport::TimeWithZone[\x08Iu:\tTime\r";

/// The UTC time a `last_sent_entry` (Rails' or ours) holds. Anything else is
/// a miss, as Rails reads an undecodable entry as nil.
fn last_sent(entry: &[u8]) -> Option<NaiveDateTime> {
    let packed = entry.strip_prefix(TWZ_HEAD)?.get(..8)?;
    let p = u32::from_le_bytes(packed[..4].try_into().ok()?);
    let s = u32::from_le_bytes(packed[4..].try_into().ok()?);
    chrono::NaiveDate::from_ymd_opt(1900 + ((p >> 14) & 0xffff) as i32, ((p >> 10) & 0xf) + 1, (p >> 5) & 0x1f)?
        .and_hms_micro_opt(p & 0x1f, (s >> 26) & 0x3f, (s >> 20) & 0x3f, s & 0xfffff)
}

#[cfg(test)]
mod tests {
    #[test]
    fn last_sent_matches_rails_bytes() {
        // Rails 8.0 wrote this for Time.zone.now.beginning_of_day on 2026-12-19.
        let rails = b"\x00\x04\x08[\x06U: ActiveSupport::TimeWithZone[\x08Iu:\tTime\r`\xae\x1f\xc0\x00\x00\x00\x00\x06:\tzoneI\"\x08UTC\x06:\x06EFI\"\x08UTC\x06;\x08TIu;\x06\r`\xae\x1f\xc0\x00\x00\x00\x00\x06;\x07@\x08";
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 19).unwrap().and_hms_opt(0, 0, 0).unwrap();
        assert_eq!(super::last_sent_entry(day), rails.to_vec());
        assert_eq!(super::last_sent(rails), Some(day));
    }
}
