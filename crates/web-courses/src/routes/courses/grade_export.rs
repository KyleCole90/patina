//! Course#publish_final_grades and the built-in Instructure CSV callback.
use crate::api::{Call, Fallback};
use crate::canvas_http::{self, Protected};
use base64::Engine;
use canvas_core::yaml::RubyValue;
use canvas_db::{courses_rows as db, feature_flags::ContextRef, submissions_grading};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions};
use canvas_policy::facts::Settings;

type Failure = (&'static str, String);

fn enabled(settings: &Settings, name: &str) -> bool {
    settings
        .get(name)
        .and_then(|v| v.as_bool())
        .unwrap_or_else(|| matches!(settings.str(name), Some("yes" | "true" | "1" | "on")))
}

/// A publishing failure is recorded on each affected enrollment before
/// CoursesController renders its normal exception response.
pub(super) async fn publish(
    call: &Call,
    course: &db::CourseFull,
    publisher: i64,
) -> Result<Option<Failure>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let Some((true, yaml)) =
        canvas_db::gradebook_rows::plugin_setting_with_yaml(pool, "grade_export").await?
    else {
        return Ok(Some((
            "RuntimeError",
            "final grade publishing disabled".into(),
        )));
    };
    let config = Settings::parse(yaml.as_deref());
    let now = call.ctx.clock.now_naive();
    let timeout = config
        .get("success_timeout")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(|| {
            crate::api::paginate::ruby_to_i(config.str("success_timeout").unwrap_or("600"))
        });
    let wait = timeout > 0 && enabled(&config, "wait_for_success");
    let default = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(default);
    let root = default * 10_000_000_000_000 + course.root_account_id;
    let ids = db::begin_grade_publication(pool, course.id, now).await?;
    if call.ctx.app.test_mode {
        let failure = send_grades(call, course, publisher, root, &config, &ids, wait)
            .await
            .map_err(Fallback::after_write)?;
        if failure.is_some() {
            return Ok(failure);
        }
    } else {
        let job =
            PerformableMethod::on_record("Course", course.id, "send_final_grades_to_endpoint")
                .arg(RubyValue::ActiveRecord {
                    class: "User".into(),
                    id: publisher,
                })
                .arg(RubyValue::Nil);
        let opts = RubyOptions {
            shard_id,
            strand: canvas_jobs::queue::Strand::N(
                "send_final_grades_to_endpoint".into(),
                Some(root.to_string()),
            ),
            ..Default::default()
        };
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if wait {
        let job = PerformableMethod::on_record(
            "Course",
            course.id,
            "expire_pending_grade_publishing_statuses",
        )
        .arg(RubyValue::Time(ruby::naive_utc_to_yaml_time(now)))
        .sender(if call.ctx.app.test_mode { ruby::Sender::SelfObject } else { ruby::Sender::Bypass });
        let run_at = chrono::Duration::try_seconds(timeout)
            .and_then(|duration| now.checked_add_signed(duration))
            .ok_or_else(|| {
                Fallback::after_write("grade publication timeout outside timestamp range")
            })?;
        let opts = RubyOptions {
            shard_id,
            run_at: Some(run_at),
            ..Default::default()
        };
        let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
        ruby::enqueue(&mut conn, &RubyJob::PerformableMethod(job), &opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    Ok(None)
}

async fn send_grades(
    call: &Call,
    course: &db::CourseFull,
    publisher: i64,
    root: i64,
    config: &Settings,
    ids: &[i64],
    wait: bool,
) -> Result<Option<Failure>, Fallback> {
    use crate::routes::assignments::{RecomputeFrom, recompute_student_scores};
    let pool = call.ctx.app.db.default_pool();
    recompute_student_scores(
        true,
        pool,
        course.id,
        RecomputeFrom::Controller,
        call.ctx.clock.now_naive(),
    )
    .await?;
    let endpoint = config.str("publish_endpoint").unwrap_or_default();
    let format = config.str("format_type").unwrap_or("instructure_csv");
    if endpoint.trim().is_empty() || format != "instructure_csv" {
        let message = if endpoint.trim().is_empty() {
            "endpoint undefined".into()
        } else {
            format!("unknown format type: {format}")
        };
        db::set_grade_publication_status(pool, ids, "error", Some(&message)).await?;
        return Ok(Some(("RuntimeError", message)));
    }
    let (posted, csv) = csv_output(call, course, publisher, config, ids).await.map_err(Fallback::after_write)?;
    let failure = if posted.is_empty() {
        None
    } else {
        let timeout = canvas_db::settings::get(pool, "send_final_grades_to_endpoint_timelimit")
            .await?
            .and_then(|v| v.parse().ok())
            .unwrap_or(15.0);
        let (url, auth) = endpoint_auth(endpoint);
        let mut headers = vec![("Content-Type", "text/csv")];
        if let Some(value) = auth.as_deref() {
            headers.push(("Authorization", value));
        }
        let request = canvas_http::post_with_headers(&url, &headers, csv.as_bytes());
        let service = format!("send_final_grades_to_endpoint:{root}");
        match canvas_http::protect(
            pool,
            &service,
            call.ctx.app.test_mode,
            call.ctx.clock,
            timeout,
            request,
        )
        .await?
        {
            // SSLCommon.post_data returns the response regardless of status.
            Protected::Ran(Ok(_)) => None,
            Protected::Ran(Err(e)) => Some(("RuntimeError", format!("{e:?}"))),
            Protected::TimedOut => Some(("Timeout::Error", "execution expired".into())),
            Protected::Cutoff => Some(("Canvas::TimeoutCutoff", service)),
        }
    };
    if let Some((_, message)) = &failure {
        db::set_grade_publication_status(pool, &posted, "error", Some(message)).await?;
    } else if !posted.is_empty() {
        db::set_grade_publication_status(
            pool,
            &posted,
            if wait { "publishing" } else { "published" },
            None,
        )
        .await?;
    }
    let sent: std::collections::HashSet<_> = posted.into_iter().collect();
    let skipped: Vec<_> = ids
        .iter()
        .copied()
        .filter(|id| !sent.contains(id))
        .collect();
    if !skipped.is_empty() {
        db::set_grade_publication_status(pool, &skipped, "unpublishable", None).await?;
    }
    Ok(failure)
}

fn endpoint_auth(url: &str) -> (String, Option<String>) {
    let Some((scheme, rest)) = url.split_once("://") else {
        return (url.into(), None);
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let Some((credentials, _)) = authority.rsplit_once('@') else {
        return (url.into(), None);
    };
    let (user, pass) = credentials.split_once(':').unwrap_or((credentials, ""));
    let raw = format!(
        "{}:{}",
        crate::activity::percent_decode(user),
        crate::activity::percent_decode(pass)
    );
    let token = base64::engine::general_purpose::STANDARD.encode(raw);
    (
        format!("{scheme}://{}", &rest[credentials.len() + 1..]),
        Some(format!("Basic {token}")),
    )
}

async fn csv_output(
    call: &Call,
    course: &db::CourseFull,
    publisher: i64,
    config: &Settings,
    ids: &[i64],
) -> Result<(Vec<i64>, String), Fallback> {
    use super::super::settings::flag_enabled;
    use super::super::w16_b2_more::csv_field;
    let pool = call.ctx.app.db.default_pool();
    let overrides = enabled(config, "include_final_grade_overrides")
        && Settings::parse(course.settings.as_deref()).truthy("allow_final_grade_override")
        && flag_enabled(call, ContextRef::Course(course.id), "final_grades_override").await?;
    let custom = overrides
        && flag_enabled(
            call,
            ContextRef::Account(crate::site_admin::id(&call.ctx).await?),
            "custom_gradebook_statuses",
        )
        .await?;
    let scheme = if course.grading_standard_id.is_some()
        || canvas_db::graphql_w12_writes::account_chain_has_grading_standard(
            pool,
            course.account_id,
        )
        .await?
    {
        let row = submissions_grading::load_grading_course(pool, course.id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        Some(
            submissions_grading::course_standard_or_default(pool, &row, call.ctx.clock.now_naive())
                .await?,
        )
    } else {
        None
    };
    let mut csv = String::from(
        "publisher_id,publisher_sis_id,course_id,course_sis_id,section_id,section_sis_id,student_id,student_sis_id,enrollment_id,enrollment_status,score",
    );
    if scheme.is_some() {
        csv.push_str(",grade");
    }
    if custom {
        csv.push_str(",custom_grade_status");
    }
    csv.push('\n');
    let mut posted = vec![];
    let field = |s: Option<&str>| match s {
        Some("") => "\"\"".into(),
        Some(s) => csv_field(s),
        None => String::new(),
    };
    for row in db::grade_export_rows(pool, ids, publisher, overrides).await? {
        let Some(score) = row.score else { continue };
        if posted.last() != Some(&row.id) {
            posted.push(row.id);
        }
        let mut values = vec![
            publisher.to_string(),
            field(row.publisher_sis.as_deref()),
            course.id.to_string(),
            field(course.sis_source_id.as_deref()),
            row.section_id.to_string(),
            field(row.section_sis.as_deref()),
            row.user_id.to_string(),
            field(row.student_sis.as_deref()),
            row.id.to_string(),
            row.status,
            super::super::home_html::ruby_float(score),
        ];
        if let Some(scheme) = &scheme {
            values.push(csv_field(&scheme.score_to_grade(score)));
        }
        if custom {
            values.push(field(row.custom_status.as_deref()));
        }
        csv.push_str(&values.join(","));
        csv.push('\n');
    }
    Ok((posted, csv))
}
