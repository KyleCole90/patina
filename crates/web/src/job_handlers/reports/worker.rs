use crate::job_handlers::Call;
use canvas_jobs::{
    queue::priority,
    ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue as R},
    worker::{Env, JobError},
};

pub(in crate::job_handlers) const TAGS: &[&str] = &[
    "AccountReport#run_report_without_delay",
    "AccountReport#run_report",
    super::runners::TAG,
];

fn report_id(call: &Call) -> Result<i64, JobError> {
    match &call.receiver {
        R::ActiveRecord { class, id } if class == "AccountReport" => Ok(*id),
        _ => Err(JobError::new("Expected AccountReport receiver")),
    }
}

pub(in crate::job_handlers) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if call.tag == super::runners::TAG {
        return super::runners::perform(env, call).await;
    }
    let id = report_id(call)?;
    let fallback = match call.args.as_slice() {
        [] | [R::Nil] => None,
        [R::Str(kind)] => Some(kind.as_str()),
        _ => return Err(JobError::new("Invalid AccountReport arguments")),
    };
    let mut tx = env.pool.begin().await?;
    let (account, user, kind, state, parameters): (i64, i64, Option<String>, String, Option<String>) = sqlx::query_as(
        "SELECT account_id,user_id,report_type,workflow_state,parameters FROM account_reports WHERE id=$1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| JobError::not_found("AccountReport"))?;
    let kind = kind.as_deref().or(fallback).unwrap_or_default();
    let now = env.now();
    let enabled = canvas_web_accounts::routes::accounts::enabled_reports(env.pool)
        .await
        .map_err(|e| JobError::new(format!("account report settings: {e:?}")))?;
    if super::title(kind).is_none() || enabled.is_some_and(|reports| !reports.contains(kind)) {
        let locale = super::parameters::Parameters::infer_locale(env.pool, account, user)
            .await
            .unwrap_or_else(|_| "en".into());
        sqlx::query("UPDATE account_reports SET parameters=coalesce(parameters,$2) WHERE id=$1")
            .bind(id)
            .bind(canvas_core::yaml::encode(&canvas_core::yaml::Value::Hash(vec![(
                canvas_core::yaml::Value::Str("locale".into()),
                canvas_core::yaml::Value::Str(locale),
            )])))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        fail(env, id, call.shard_id).await?;
        return Ok(());
    }
    if matches!(state.as_str(), "aborted" | "deleted") {
        let root = canvas_db::accounts_rows::find_account(env.pool, account)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?
            .resolved_root_account_id();
        let locale = super::parameters::Parameters::infer_locale(env.pool, account, user)
            .await
            .unwrap_or_else(|_| "en".into());
        let title = super::account_report_title(kind);
        let mut params = parameters
            .as_deref()
            .map(canvas_core::yaml::decode_ruby)
            .transpose()
            .map_err(|e| JobError::new(format!("report parameters: {e:?}")))?
            .unwrap_or(R::Hash(vec![]));
        let aborted_text = canvas_web_core::i18n::t_inferred(&locale, "Report has been aborted", &[]);
        if let R::Hash(fields) = &mut params {
            fields.retain(|(key, _)| key != &R::Str("extra_text".into()) && key != &R::Str("locale".into()));
            fields.push((R::Str("locale".into()), R::Str(locale.clone())));
            fields.push((R::Str("extra_text".into()), R::Str(aborted_text)));
        }
        let message = format!("Generating the report, {title}, stopped.");
        sqlx::query("UPDATE account_reports SET message=$2,parameters=$3,progress=100,end_at=COALESCE(end_at,$4),updated_at=$4 WHERE id=$1")
            .bind(id).bind(&message)
            .bind(canvas_core::yaml::encode_ruby(&params)).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        let loaded = super::parameters::Parameters::load(env.pool, account, root, user, Some(id), None)
            .await
            .map_err(|e| JobError::new(e.to_string()))?;
        if !loaded.enabled("skip_message") {
            notify(env.pool, id, account, root, user, None, &message, &locale, now).await?;
        }
        return Ok(());
    }
    sqlx::query(
        "UPDATE account_reports SET workflow_state='running',report_type=$2,start_at=$3,updated_at=$3,
        job_ids=CASE WHEN $4=ANY(job_ids) THEN job_ids ELSE array_append(job_ids,$4) END WHERE id=$1",
    )
    .bind(id)
    .bind(kind)
    .bind(now)
    .bind(call.job_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let shard = call.shard_id.unwrap_or(env.current_shard_id().await?);
    if let Err(e) = super::generate(env.pool, account, user, kind, env.flags, shard, now, Some(id), None, None).await {
        tracing::error!(report=id, error=%e, "Account report generation failed");
        fail_and_notify(env, id, account, user, kind, call.shard_id).await?;
    }
    Ok(())
}

pub(super) async fn fail_and_notify(
    env: &Env<'_>,
    id: i64,
    account: i64,
    user: i64,
    kind: &str,
    shard_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    let now = env.now();
    let root = canvas_db::accounts_rows::find_account(env.pool, account)
        .await?
        .map(|a| a.resolved_root_account_id())
        .unwrap_or(account);
    let params = super::parameters::Parameters::load(env.pool, account, root, user, Some(id), None)
        .await
        .ok();
    let locale = params.as_ref().map(|p| p.locale.as_str()).unwrap_or("en");
    let title = super::account_report_title(kind);
    let message = canvas_web_core::i18n::t_inferred(
        locale,
        "Generating the report, %{title}, failed.",
        &[("title", &title)],
    );
    let fail_text = canvas_web_core::i18n::t_inferred(
        locale,
        "Failed, the report failed to generate a file. Please try again.",
        &[],
    );
    let updated_params = params.as_ref().map(|p| p.finish(Some(&fail_text), &[]));
    sqlx::query(
        "UPDATE account_reports SET message=$2,parameters=COALESCE($3,parameters),progress=100,
        end_at=COALESCE(end_at,$4),updated_at=$4 WHERE id=$1",
    )
    .bind(id)
    .bind(&message)
    .bind(updated_params)
    .bind(now)
    .execute(env.pool)
    .await?;
    fail(env, id, shard_id).await?;
    if !params.as_ref().is_some_and(|p| p.enabled("skip_message")) {
        notify(env.pool, id, account, root, user, None, &message, locale, now).await?;
    }
    Ok(())
}

pub(super) async fn fail(env: &Env<'_>, id: i64, shard_id: Option<i64>) -> Result<(), sqlx::Error> {
    let mut tx = env.pool.begin().await?;
    let now = env.now();
    let changed = sqlx::query(
        "UPDATE account_reports SET workflow_state='error',updated_at=$2
        WHERE id=$1 AND workflow_state IN ('created','running','compiling')",
    )
    .bind(id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() != 0 {
        sqlx::query(
            "UPDATE account_report_runners SET workflow_state='aborted',updated_at=$2
            WHERE account_report_id=$1 AND workflow_state IN ('created','running')",
        )
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        let job = PerformableMethod::on_record("AccountReport", id, "delete_account_report_rows")
            .sender(ruby::Sender::SelfObject);
        let opts = RubyOptions {
            priority: priority::LOWER,
            shard_id,
            ..Default::default()
        };
        ruby::enqueue(&mut tx, &RubyJob::PerformableMethod(job), &opts, now)
            .await
            .map_err(|e| sqlx::Error::Protocol(format!("report cleanup: {e:?}")))?;
    }
    tx.commit().await
}

pub(in crate::job_handlers) async fn on_permanent_failure(
    env: &Env<'_>,
    call: &Call,
    _: &JobError,
) -> Result<(), sqlx::Error> {
    if call.tag == super::runners::TAG {
        if let Some(R::ActiveRecord { class, id }) = call.args.first()
            && class == "AccountReportRunner"
            && let Some(report) = sqlx::query_scalar("SELECT account_report_id FROM account_report_runners WHERE id=$1")
                .bind(id)
                .fetch_optional(env.pool)
                .await?
        {
            fail(env, report, call.shard_id).await?;
        }
    } else if let Ok(id) = report_id(call) {
        fail(env, id, call.shard_id).await?;
    }
    Ok(())
}

pub(super) async fn notify(
    pool: &sqlx::PgPool,
    report: i64,
    account: i64,
    root: i64,
    user: i64,
    attachment: Option<i64>,
    message: &str,
    locale: &str,
    now: chrono::NaiveDateTime,
) -> Result<(), sqlx::Error> {
    use canvas_db::notify_store as store;
    use canvas_web_core::{i18n, notifications as mail, redirect::html_escape};
    let notif_name = if attachment.is_some() {
        "Report Generated"
    } else {
        "Report Generation Failed"
    };
    let Some(notification) = store::notification_by_name(pool, notif_name).await? else {
        return Ok(());
    };
    let subject = if attachment.is_some() {
        i18n::t(locale, "messages.report_generated.email.subject", "Report Generated", &[])
    } else {
        i18n::t(
            locale,
            "messages.report_generation_failed.email.subject",
            "Report Generation Failed",
            &[],
        )
    };
    let plan = store::plan_for(pool, &notification, &[user], &[], Some(root), None, Some(now)).await?;
    let base = std::env::var("CANVAS_BASE_URL").unwrap_or_else(|_| {
        if let Some(host) = super::outcomes::default_host_from_domain_yml() {
            let scheme = if std::env::var("RAILS_ENV").as_deref() == Ok("production") {
                "https"
            } else {
                "http"
            };
            format!("{scheme}://{host}")
        } else {
            "http://localhost".to_owned()
        }
    });
    let (link, body, footer) = if let Some(id) = attachment {
        let link = format!("{base}/accounts/{account}/files/{id}/download");
        let plain_label = i18n::t(
            locale,
            "messages.report_generated.email.link_message",
            "Click here to download the report:",
            &[],
        );
        let html_label = i18n::t(
            locale,
            "messages.report_generated.email.html.link_message",
            "Click here to download the report",
            &[],
        );
        let body = format!("  \n{message}\n\n\n{plain_label}\n{link}\n");
        let footer = format!(
            "<a href=\"{}\">\n    {}\n  </a>",
            html_escape(&link),
            html_escape(&html_label)
        );
        (link, body, Some(footer))
    } else {
        (format!("{base}/accounts/{account}"), format!("\n{message}\n"), None)
    };
    let from_name = mail::outgoing_email_default_name(pool, root)
        .await
        .map_err(|e| sqlx::Error::Protocol(format!("report sender: {e:?}")))?;
    let indent = if attachment.is_some() { "  " } else { "" };
    let inner = format!(
        "{indent}\n<p><strong>{}</strong></p>\n\n<p>{}</p>\n",
        html_escape(&subject),
        html_escape(message)
    );
    let rendered = store::Rendered {
        subject,
        body: mail::with_footer(&base, &body),
        html_body: mail::layout(&base, &inner, footer.as_deref()),
        url: Some(link),
        from_name: Some(from_name),
        reply_to_name: None,
    };
    store::write(
        pool,
        &notification,
        &plan,
        "AccountReport",
        report,
        Some(root),
        &[rendered],
        now,
    )
    .await?;
    Ok(())
}
