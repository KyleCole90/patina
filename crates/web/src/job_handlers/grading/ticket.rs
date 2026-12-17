//! ErrorReport#send_to_external. Plugin settings select one connector.
//! The exported subject and URL are truncated in memory only.
use super::{Call, Env, JobError, R};
use canvas_core::yaml::{self, Value as Y};
use canvas_jobs::ruby::{self, RubyJob, RubyOptions};
use canvas_web_core::canvas_http;
use chrono::Datelike;
use serde_json::json;

fn decode(raw: Option<&str>) -> Result<Y, JobError> {
    raw.map(yaml::decode)
        .transpose()
        .map(|v| v.unwrap_or(Y::Nil))
        .map_err(|e| JobError::new(e.ruby_message()))
}
async fn setting(env: &Env<'_>, name: &str, key: &str) -> Result<Option<String>, JobError> {
    let Some((Some(data), disabled)) = canvas_db::settings::plugin_setting(env.pool, name).await?
    else {
        return Ok(None);
    };
    if disabled == Some(true) {
        return Ok(None);
    }
    let value = decode(Some(&data))?;
    // PluginSetting.settings_for_plugin is indexed with a Symbol in Ruby.
    Ok(value.as_hash().and_then(|h| {
        h.iter().find_map(|(k, v)| {
            matches!(k,Y::Symbol(s) if s==key)
                .then(|| v.as_str().map(str::to_owned))
                .flatten()
        })
    }))
}
fn truncate(s: &str) -> String {
    if s.chars().count() > 255 {
        format!("{}...", s.chars().take(252).collect::<String>())
    } else {
        s.to_owned()
    }
}
fn origin(s: &str) -> String {
    if s.chars().count() <= 255 {
        return s.to_owned();
    }
    let (base, query) = s.split_once('?').unwrap_or((s, ""));
    let base = base.split('#').next().unwrap_or(base);
    if query.is_empty() {
        return base.to_owned();
    }
    let room = 254usize.saturating_sub(base.chars().count());
    format!(
        "{base}?{}",
        query
            .split('#')
            .next()
            .unwrap_or("")
            .chars()
            .take(room)
            .collect::<String>()
    )
}
fn impersonation_url(s: &str, user: i64) -> Option<String> {
    let (raw, fragment) = s
        .split_once('#')
        .map_or((s, ""), |(r, _)| (r, &s[r.len()..]));
    let (base, query) = raw.split_once('?').unwrap_or((raw, ""));
    let mut pairs = std::collections::BTreeMap::new();
    for part in query.split('&').filter(|v| !v.is_empty()) {
        let (key, value) = part.split_once('=')?;
        pairs.insert(key, value.to_string());
    }
    pairs.insert("become_user_id", user.to_string());
    let encoded = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    Some(format!("{base}?{encoded}{fragment}"))
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let R::ActiveRecord { id, .. } = &call.receiver else {
        return Err(JobError::new("Missing error report"));
    };
    let report = canvas_db::misc_rows::find_error_report(env.pool, *id)
        .await?
        .ok_or_else(|| JobError::not_found("ErrorReport"))?;
    let Some(plugin) = setting(env, "ticketing_system", "type").await? else {
        return Ok(());
    };
    let web = match plugin.as_str() {
        "canvas_ticketing_by_email" => false,
        "canvas_ticketing_by_web_post" => true,
        _ => return Ok(()),
    };
    let Some(destination) = setting(
        env,
        &plugin,
        if web { "endpoint_uri" } else { "email_address" },
    )
    .await?
    else {
        return Ok(());
    };
    let data = decode(report.data.as_deref())?
        .as_json()
        .map_err(|e| JobError::new(e.ruby_message()))?;
    let http = decode(report.http_env.as_deref())?
        .as_json()
        .map_err(|e| JobError::new(e.ruby_message()))?;
    let domain = canvas_web_core::routes::context_pages::extra::domain_config(env.local)
        .0
        .as_deref()
        .unwrap_or("localhost");
    let mut email = report.email.filter(|s| !s.is_empty());
    if email.is_none()
        && let Some(user) = report.user_id
    {
        email = canvas_db::notify_store::user_primary_email(env.pool, user).await?;
    }
    let email = email.unwrap_or_else(|| {
        format!(
            "unknown-{}@instructure.example.com",
            domain.replace(|c: char| !c.is_ascii_alphanumeric(), "-")
        )
    });
    let url = report.url.as_deref().map(origin);
    let impersonation_url = url
        .as_deref()
        .zip(report.user_id)
        .and_then(|(s, id)| impersonation_url(s, id))
        .map(|s| if web { truncate(&s) } else { s });
    let kind = report
        .backtrace
        .as_deref()
        .and_then(|s| s.lines().next())
        .and_then(|s| s.strip_prefix("Posted as"))
        .and_then(|s| s.split_once('_'))
        .and_then(|(_, s)| s.split_once('_'))
        .map(|(kind, _)| kind)
        .filter(|s| s.bytes().all(|b| b.is_ascii_uppercase()))
        .unwrap_or("ERROR");
    let sub = if let Some(course) = data["context_asset_string"]
        .as_str()
        .and_then(|v| v.strip_prefix("course_"))
        .and_then(|v| v.parse::<i64>().ok())
    {
        sqlx::query_scalar::<_, i64>("SELECT account_id FROM courses WHERE id=$1")
            .bind(course)
            .fetch_optional(env.pool)
            .await?
            .map(|id| format!("subaccount_{id}"))
    } else {
        None
    };
    let doc = json!({
        "subject":report.subject.as_deref().map(truncate),"description":report.comments,"report_type":kind,
        "error_message":report.message,"perceived_severity":data["user_perceived_severity"].as_str().unwrap_or(""),
        "account_id":report.account_id,"account_domain":report.account_id.map(|_|domain),"report_origin_url":url,
        "reporter":{"canvas_id":report.user_id.map(|u|u.to_string()).unwrap_or_default(),"email":email,
            "name":report.user_name.as_deref().unwrap_or("Unknown User"),"role":data["user_roles"],"become_user_uri":impersonation_url,"environment":http},
        "canvas_details":{"request_context_id":report.request_context_id,"error_report_id":id,"sub_account":sub}
    });
    if web {
        let body = doc
            .to_string()
            .replace('&', "\\u0026")
            .replace('<', "\\u003c")
            .replace('>', "\\u003e");
        canvas_http::post_with_headers(
            &destination,
            &[("Content-Type", "application/x-www-form-urlencoded")],
            body.as_bytes(),
        )
        .await
        .map_err(|e| JobError::new(format!("{e:?}")))?;
        return Ok(());
    }
    let body = serde_json::to_string_pretty(&doc).map_err(|e| JobError::new(e.to_string()))?;
    let now = env.now();
    let week = now.date().iso_week();
    let mut tx = env.pool.begin().await?;
    let message_id:i64=sqlx::query_scalar(&format!(r#"INSERT INTO public.messages_{}_{:02}
        (id,"to","from",subject,body,delay_for,dispatch_at,workflow_state,context_id,context_type,
         created_at,updated_at,path_type,from_name,to_email,root_account_id)
        VALUES(nextval('public.messages_id_seq'),$1,$2,'Canvas Error Report',$3,0,$4,'staged',$5,'ErrorReport',
               $4,$4,'email','Instructure Canvas',true,$6) RETURNING id"#,week.year(),week.week()))
        .bind(destination).bind(email).bind(body).bind(now).bind(id).bind(report.account_id).fetch_one(&mut *tx).await?;
    let opts = RubyOptions {
        priority: 25,
        max_attempts: 15,
        run_at: Some(now),
        shard_id: ruby::shard_id_from_default(canvas_db::default_shard_id(env.pool).await?),
        ..Default::default()
    };
    ruby::enqueue(
        &mut tx,
        &RubyJob::MessageDeliverWorker { message_id },
        &opts,
        now,
    )
    .await
    .map_err(|e| JobError::new(format!("{e:?}")))?;
    tx.commit().await?;
    Ok(())
}
