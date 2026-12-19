//! Account report exporters shared by the operator console and the worker.
mod activity;
mod grades;
mod outcome_export;
mod outcomes;
pub(crate) use outcomes::resolve_host;
mod parameters;
mod runners;
mod sis;
mod worker;
pub(super) use worker::{TAGS, on_permanent_failure, perform};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
use canvas_db::{self as db, files_store as files};
use canvas_jobs::chrono::{NaiveDateTime, Utc};
use canvas_web_core::{file_store, routes::courses::w16_b2_more::csv_field};
use sqlx::{PgPool, Row};

fn row(csv: &mut String, fields: &[&str]) {
    for (i, field) in fields.iter().enumerate() {
        if i > 0 {
            csv.push(',');
        }
        csv.push_str(&csv_field(field));
    }
    csv.push('\n');
}

async fn developer_keys(pool: &PgPool, account: i64, shard: i64) -> Result<(String, i64)> {
    use db::dev_keys_store::{self as keys, Owner};
    let mut csv = String::from(
        "Global ID,Key Name,Inherited from Parent Account,Contact Info,Key Type,Placements,Status,Permitted API Endpoints\n",
    );
    let mut count = 0;
    let site = db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let mut chain = keys::account_chain(pool, account).await?;
    chain.reverse();
    for owner in [Owner::Account(account), Owner::SiteAdmin { visible_only: true }] {
        let mut list = keys::list(pool, owner, None).await?;
        list.sort_by_key(|k| k.id);
        for k in list {
            let key = db::developer_keys::find(pool, k.id).await?.ok_or("key disappeared")?;
            let status = db::developer_keys::binding_state(pool, &key, site, &chain).await?;
            let mut placements = Vec::new();
            if k.lti_registration_id.is_some()
                && let Some(config) = db::lti_reg_rows::tool_config_for_dk(pool, k.id).await?
            {
                let items: Vec<serde_json::Value> = serde_json::from_str(&config.placements)?;
                for item in items {
                    if item["placement"].is_string() {
                        placements.push(item["placement"].to_string());
                    }
                }
            }
            let placements = if placements.is_empty() {
                "None".into()
            } else {
                format!("[{}]", placements.join(", "))
            };
            let scopes = match k.scopes.as_deref() {
                Some(raw) => canvas_core::yaml::decode(raw)
                    .and_then(|v| v.as_json())
                    .map_err(|e| format!("key scopes: {e:?}"))?,
                None => serde_json::Value::Null,
            };
            let scope = if let Some(a) = scopes.as_array().filter(|a| !a.is_empty()) {
                format!("[{}]", a.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(", "))
            } else {
                "All".into()
            };
            row(
                &mut csv,
                &[
                    &(if k.id >= canvas_core::id::IDS_PER_SHARD {
                        k.id
                    } else {
                        shard * canvas_core::id::IDS_PER_SHARD + k.id
                    })
                    .to_string(),
                    k.name.as_deref().unwrap_or(""),
                    if k.account_id == Some(account) { "false" } else { "true" },
                    k.email.as_deref().unwrap_or(""),
                    if k.is_lti_key { "LTI Key" } else { "API Key" },
                    &placements,
                    match status.as_deref() {
                        Some("on") => "On",
                        Some("off") => "Off",
                        _ => "Allow",
                    },
                    &scope,
                ],
            );
            count += 1;
        }
    }
    Ok((csv, count))
}

async fn courses(
    pool: &PgPool,
    account: i64,
    root: i64,
    user: i64,
    kind: &str,
    registry: &canvas_flags::Registry,
    parameters: &parameters::Parameters,
) -> Result<(String, i64)> {
    let term = parameters.term;
    let include_deleted = parameters.enabled("include_deleted");
    let created_by_sis = parameters.enabled("created_by_sis");
    let storage = kind == "course_storage_csv";
    let sis = kind == "sis_export_csv";
    let provisioning = kind == "provisioning_csv";
    let mut csv = if kind == "unused_courses_csv" {
        "course id,course sis id,short name,long name,status,created at\n"
    } else if sis {
        "course_id,integration_id,short_name,long_name,account_id,term_id,status,start_date,end_date,course_format,blueprint_course_id\n"
    } else if provisioning {
        "canvas_course_id,course_id,integration_id,short_name,long_name,canvas_account_id,account_id,canvas_term_id,term_id,status,start_date,end_date,course_format,canvas_blueprint_course_id,blueprint_course_id,created_by_sis\n"
    } else if storage {
        "id,sis id,short name,name,account id,account sis id,account name,storage used in MB,sum of all files in MB\n"
    } else {
        "id,sis id,short name,name,start date,end date\n"
    }
    .to_owned();
    let format_date = |date: Option<NaiveDateTime>| date.map(|d| parameters.format_time(d)).unwrap_or_default();
    if matches!(kind, "student_assignment_outcome_map_csv" | "outcome_results_csv") {
        return outcomes::report(
            pool,
            account,
            root,
            user,
            kind == "outcome_results_csv",
            outcome_export::scales(pool, root, registry).await?,
            registry,
            parameters,
            format_date,
        )
        .await;
    }
    if matches!(
        kind,
        "last_user_access_csv"
            | "last_enrollment_activity_csv"
            | "zero_activity_csv"
            | "eportfolio_report_csv"
            | "user_access_tokens_csv"
            | "lti_report_csv"
    ) {
        return activity::export(pool, account, root, kind, parameters, format_date).await;
    }
    let records=sqlx::query("SELECT c.created_at,c.id,c.sis_source_id,c.course_code,c.name,c.start_at,c.conclude_at,
            c.restrict_enrollments_to_course_dates,c.account_id,a.sis_source_id AS account_sis,a.name AS account_name,
            c.integration_id,c.workflow_state,c.settings,c.enrollment_term_id,c.sis_batch_id IS NOT NULL AS imported,
            t.sis_source_id AS term_sis,blueprint.id AS blueprint_id,blueprint.sis_source_id AS blueprint_sis
        FROM courses c JOIN accounts a ON a.id=c.account_id
        LEFT JOIN enrollment_terms t ON t.id=c.enrollment_term_id
        LEFT JOIN LATERAL (
            SELECT b.id,b.sis_source_id FROM master_courses_child_subscriptions s
            JOIN master_courses_master_templates m ON m.id=s.master_template_id
            JOIN courses b ON b.id=m.course_id
            WHERE s.child_course_id=c.id AND s.workflow_state='active'
              AND m.workflow_state='active' AND m.full_course ORDER BY s.id DESC LIMIT 1
        ) blueprint ON $3 IN ('sis_export_csv','provisioning_csv')
        WHERE c.root_account_id=$1 AND ($4::bigint IS NULL OR c.enrollment_term_id=$4) AND ($1=$2 OR EXISTS(SELECT 1 FROM course_account_associations ca
            WHERE ca.account_id=$2 AND ca.course_id=c.id AND ca.course_section_id IS NULL))
        AND CASE $3::text WHEN 'recently_deleted_courses_csv' THEN c.workflow_state='deleted' AND c.updated_at>now()-interval '30 days'
            WHEN 'unused_courses_csv' THEN c.workflow_state<>'deleted'
                AND NOT EXISTS(SELECT FROM assignments WHERE context_type='Course' AND context_id=c.id AND workflow_state<>'deleted')
                AND NOT EXISTS(SELECT FROM attachments WHERE context_type='Course' AND context_id=c.id AND file_state<>'deleted')
                AND NOT EXISTS(SELECT FROM discussion_topics WHERE context_type='Course' AND context_id=c.id AND workflow_state<>'deleted')
                AND NOT EXISTS(SELECT FROM context_modules WHERE context_type='Course' AND context_id=c.id AND workflow_state<>'deleted')
                AND NOT EXISTS(SELECT FROM quizzes WHERE context_type='Course' AND context_id=c.id AND workflow_state<>'deleted')
                AND NOT EXISTS(SELECT FROM wiki_pages WHERE wiki_id=c.wiki_id AND workflow_state<>'deleted')
            WHEN 'public_courses_csv' THEN c.is_public AND c.workflow_state<>'deleted'
            WHEN 'unpublished_courses_csv' THEN c.workflow_state IN ('claimed','created')
            WHEN 'sis_export_csv' THEN c.sis_source_id IS NOT NULL AND (NOT $6 OR c.sis_batch_id IS NOT NULL)
                AND CASE WHEN $5 THEN (c.workflow_state='deleted' AND c.updated_at>now()-interval '120 days') OR c.workflow_state<>'deleted' OR c.sis_source_id IS NOT NULL
                    ELSE c.workflow_state NOT IN ('completed','deleted') END
            WHEN 'provisioning_csv' THEN (NOT $6 OR c.sis_batch_id IS NOT NULL)
                AND CASE WHEN $5 THEN (c.workflow_state='deleted' AND c.updated_at>now()-interval '120 days') OR c.workflow_state<>'deleted' OR c.sis_source_id IS NOT NULL
                    ELSE c.workflow_state NOT IN ('completed','deleted') END
            WHEN 'course_storage_csv' THEN c.workflow_state<>'deleted' ELSE false END ORDER BY c.id")
        .bind(root).bind(account).bind(kind).bind(term).bind(include_deleted).bind(created_by_sis).fetch_all(pool).await?;
    for r in &records {
        let id: i64 = r.try_get("id")?;
        let text = |col: &str| r.try_get::<Option<String>, _>(col).map(Option::unwrap_or_default);
        let mut fields = vec![
            id.to_string(),
            text("sis_source_id")?,
            text("course_code")?,
            text("name")?,
        ];
        if sis || provisioning {
            if sis {
                fields.remove(0);
            }
            fields.insert(if sis { 1 } else { 2 }, text("integration_id")?);
            if provisioning {
                fields.push(r.try_get::<i64, _>("account_id")?.to_string());
            }
            fields.push(text("account_sis")?);
            if provisioning {
                fields.push(r.try_get::<i64, _>("enrollment_term_id")?.to_string());
            }
            fields.push(text("term_sis")?);
            let wf = text("workflow_state")?;
            let status = if sis {
                match wf.as_str() {
                    "deleted" => "deleted",
                    "completed" => "completed",
                    _ => "active",
                }
            } else {
                match wf.as_str() {
                    "created" | "claimed" => "unpublished",
                    "completed" => "concluded",
                    "deleted" => "deleted",
                    "available" => "active",
                    _ => "",
                }
            };
            fields.push(status.to_owned());
        }
        if kind == "unused_courses_csv" {
            fields.push(
                match text("workflow_state")?.as_str() {
                    "claimed" | "created" => "unpublished",
                    "completed" => "concluded",
                    "available" => "active",
                    _ => "",
                }
                .to_owned(),
            );
            fields.push(format_date(r.try_get("created_at")?));
        } else if storage {
            let used = files::get_quota(pool, "Course", id, None).await?.1;
            let all: i64 = sqlx::query_scalar(
                "SELECT coalesce(sum(CASE WHEN size<512 THEN 512 ELSE size END),0)::bigint
                FROM attachments WHERE context_type='Course' AND context_id=$1 AND file_state='available'",
            )
            .bind(id)
            .fetch_one(pool)
            .await?;
            let mb = |bytes: i64| format!("{:?}", (bytes as f64 / 10000.).round() / 100.);
            fields.extend([
                r.try_get::<i64, _>("account_id")?.to_string(),
                text("account_sis")?,
                text("account_name")?,
                mb(used),
                mb(all),
            ]);
        } else if r
            .try_get::<Option<bool>, _>("restrict_enrollments_to_course_dates")?
            .unwrap_or(false)
        {
            fields.extend([
                format_date(r.try_get("start_at")?),
                format_date(r.try_get("conclude_at")?),
            ]);
        } else {
            fields.extend([String::new(), String::new()]);
        }
        if sis || provisioning {
            let settings = text("settings")?;
            let format = if settings.is_empty() {
                String::new()
            } else {
                canvas_core::yaml::decode(&settings)
                    .and_then(|v| v.as_json())
                    .map_err(|e| format!("course settings: {e:?}"))?["course_format"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            };
            fields.push(format);
            if provisioning {
                fields.push(
                    r.try_get::<Option<i64>, _>("blueprint_id")?
                        .map(|id| id.to_string())
                        .unwrap_or_default(),
                );
            }
            fields.push(text("blueprint_sis")?);
            if provisioning {
                fields.push(r.try_get::<bool, _>("imported")?.to_string());
            }
        }
        row(&mut csv, &fields.iter().map(String::as_str).collect::<Vec<_>>());
    }
    Ok((csv, records.len() as i64))
}

pub async fn run(pool: &PgPool, account: i64, user: i64, kind: &str, registry: &canvas_flags::Registry) -> Result<i64> {
    run_with_params(pool, account, user, kind, None, registry).await
}

pub async fn run_with_params(
    pool: &PgPool,
    account: i64,
    user: i64,
    kind: &str,
    params: Option<serde_json::Value>,
    registry: &canvas_flags::Registry,
) -> Result<i64> {
    let selected: Option<String> = sqlx::query_scalar("SELECT current_setting('canvas.console_shard',true)")
        .fetch_one(pool)
        .await?;
    let shard = match selected {
        Some(id) => id.parse()?,
        None => db::default_shard_id(pool).await?,
    };
    generate(
        pool,
        account,
        user,
        kind,
        registry,
        shard,
        Utc::now().naive_utc(),
        None,
        None,
        params.as_ref(),
    )
    .await
}

/// `AccountReport#title`: `report_type.titleize`, where CSV is a Canvas acronym.
pub(super) fn account_report_title(kind: &str) -> String {
    kind.split('_')
        .map(|part| {
            if part == "csv" {
                return part.to_uppercase();
            }
            let mut chars = part.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().to_string() + chars.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn title(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "students_with_no_submissions_csv" => "Students with no submissions",
        "student_assignment_outcome_map_csv" => "Student Competency",
        "outcome_results_csv" => "Outcome Results",
        "outcome_export_csv" => "Outcome Export",
        "grade_export_csv" => "Grade Export",
        "mgp_grade_export_csv" => "Multiple Grading Periods Grade Export",
        "unused_courses_csv" => "Unused Courses",
        "last_user_access_csv" => "Last User Access",
        "last_enrollment_activity_csv" => "Last Enrollment Activity",
        "zero_activity_csv" => "Zero Activity",
        "eportfolio_report_csv" => "Eportfolio Report",
        "user_access_tokens_csv" => "User Access Tokens",
        "lti_report_csv" => "LTI Report",
        "developer_key_report_csv" => "Developer Keys Report",
        "sis_export_csv" => "SIS Export",
        "provisioning_csv" => "Provisioning",
        "unpublished_courses_csv" => "Unpublished Courses",
        "public_courses_csv" => "Public Courses",
        "recently_deleted_courses_csv" => "Recently Deleted Courses",
        "course_storage_csv" => "Course Storage",
        _ => return None,
    })
}

fn localized_title(kind: &str, locale: &str) -> Option<String> {
    use canvas_web_core::i18n;
    Some(match kind {
        "students_with_no_submissions_csv" => {
            i18n::t(locale, "students_with_no_submissions_title", "Students with no submissions", &[])
        }
        "student_assignment_outcome_map_csv" => {
            i18n::t(locale, "student_assignment_outcome_map_title", "Student Competency", &[])
        }
        "outcome_results_csv" => i18n::t(locale, "outcome_results_title", "Outcome Results", &[]),
        "outcome_export_csv" => i18n::t_inferred(locale, "Outcome Export", &[]),
        "grade_export_csv" => i18n::t(locale, "grade_export_title", "Grade Export", &[]),
        "mgp_grade_export_csv" => i18n::t_inferred(locale, "Multiple Grading Periods Grade Export", &[]),
        "unused_courses_csv" => i18n::t(locale, "unused_courses_title", "Unused Courses", &[]),
        "last_user_access_csv" => i18n::t(locale, "last_user_access_title", "Last User Access", &[]),
        "last_enrollment_activity_csv" => i18n::t_inferred(locale, "Last Enrollment Activity", &[]),
        "zero_activity_csv" => i18n::t(locale, "zero_activity_title", "Zero Activity", &[]),
        "eportfolio_report_csv" => i18n::t_inferred(locale, "Eportfolio Report", &[]),
        "user_access_tokens_csv" => i18n::t(locale, "user_access_tokens_title", "User Access Tokens", &[]),
        "lti_report_csv" => i18n::t_inferred(locale, "LTI Report", &[]),
        "developer_key_report_csv" => i18n::t_inferred(locale, "Developer Keys Report", &[]),
        "sis_export_csv" => i18n::t(locale, "sis_export_title", "SIS Export", &[]),
        "provisioning_csv" => i18n::t(locale, "provisioning_title", "Provisioning", &[]),
        "unpublished_courses_csv" => i18n::t(locale, "unpublished_courses_title", "Unpublished Courses", &[]),
        "public_courses_csv" => i18n::t(locale, "public_courses_title", "Public Courses", &[]),
        "recently_deleted_courses_csv" => {
            i18n::t(locale, "recently_deleted_courses_title", "Recently Deleted Courses", &[])
        }
        "course_storage_csv" => i18n::t_inferred(locale, "Course Storage", &[]),
        _ => return None,
    })
}

async fn generate(
    pool: &PgPool,
    account: i64,
    user: i64,
    kind: &str,
    registry: &canvas_flags::Registry,
    shard: i64,
    now: NaiveDateTime,
    queued: Option<i64>,
    compiled: Option<grades::Export>,
    inline_params: Option<&serde_json::Value>,
) -> Result<i64> {
    use canvas_web_core::i18n;
    let _ = title(kind).ok_or("unknown account report")?;
    let owner = db::accounts_rows::find_account(pool, account)
        .await?
        .ok_or("account not found")?;
    db::users::find(pool, user).await?.ok_or("user not found")?;
    let root = owner.resolved_root_account_id();
    let store = file_store::LocalStore::from_env(std::env::var("RAILS_ENV").as_deref() == Ok("test"))
        .map_err(|e| format!("file store: {e:?}"))?;
    let parameters = parameters::Parameters::load(pool, account, root, user, queued, inline_params).await?;
    let locale = parameters.locale.clone();
    let localized_report_title = localized_title(kind, &locale).ok_or("unknown account report")?;

    let dev = kind == "developer_key_report_csv";
    let mut date_range = None;
    let multi = kind == "mgp_grade_export_csv";
    let compiling = compiled.is_some();
    let mut grade_export = None;
    let mut sis_files = None;
    let (csv, count) = if multi || kind == "grade_export_csv" {
        let grade = if let Some(grade) = compiled {
            grade
        } else {
            let mode = if queued.is_some() {
                grades::Mode::Schedule
            } else {
                grades::Mode::Inline
            };
            let plan = grades::plan(pool, account, root, multi, registry, mode, &parameters).await?;
            if let Some(id) = queued
                && !plan.batches.is_empty()
            {
                let mut parts = vec![parameters.term_label()];
                if let Some(d) = parameters.include_deleted_label() {
                    parts.push(d);
                }
                if let Some(l) = parameters.limiting_period_label() {
                    parts.push(l);
                }
                let sched_extra = parts.join(" ");
                runners::schedule(
                    pool,
                    id,
                    account,
                    root,
                    shard,
                    now,
                    plan,
                    multi,
                    parameters.enabled("include_deleted"),
                    &parameters.finish(Some(&sched_extra), &[]),
                )
                .await?;
                return Ok(id);
            }
            grades::compile(plan, multi)?
        };
        let count = grade.current - 1;
        grade_export = Some(grade);
        (String::new(), count)
    } else if kind == "students_with_no_submissions_csv" {
        let (csv, count, extra, pairs) =
            activity::missing_submissions(pool, account, root, now, &parameters).await?;
        date_range = Some((extra, pairs));
        (csv, count)
    } else if matches!(kind, "sis_export_csv" | "provisioning_csv") {
        let files = sis::export(
            pool,
            account,
            root,
            user,
            kind,
            registry,
            &parameters,
            queued.is_none() && inline_params.is_none(),
        )
        .await?;
        let count = files.count;
        sis_files = Some(files);
        (String::new(), count)
    } else if dev {
        developer_keys(pool, account, shard).await?
    } else if kind == "outcome_export_csv" {
        outcome_export::export(pool, account, root, registry).await?
    } else {
        courses(pool, account, root, user, kind, registry, &parameters).await?
    };
    let multi = multi || sis_files.as_ref().is_some_and(|f| f.zipped);

    // Assemble localized extra_text matching Rails per report type
    let mut extra_pairs: Vec<(String, canvas_core::yaml::RubyValue)> = Vec::new();
    let extra_text = if let Some((extra, pairs)) = date_range {
        extra_pairs = pairs;
        extra
    } else if dev || kind == "outcome_export_csv" {
        String::new()
    } else if kind == "eportfolio_report_csv" {
        let mut parts = Vec::new();
        if let Some(d) = parameters.include_deleted_label() {
            parts.push(d);
        }
        if parameters.enabled("no_enrollments") {
            parts.push(i18n::t_inferred(&locale, "Only users with no enrollments", &[]));
        }
        parts.join(" ")
    } else if matches!(kind, "user_access_tokens_csv" | "lti_report_csv") {
        parameters.include_deleted_label().unwrap_or_default()
    } else if let Some(files) = &sis_files {
        if queued.is_none() && inline_params.is_none() {
            extra_pairs.push(("courses".into(), canvas_core::yaml::RubyValue::Bool(true)));
        }
        let mut parts = vec![parameters.term_label()];
        if let Some(d) = parameters.include_deleted_label() {
            parts.push(d);
        }
        if let Some(roles) = parameters.enrollment_filter() {
            parts.push(format!("Include Enrollment Roles: {};", parameters::to_sentence(&roles)));
        }
        if let Some(states) = parameters.enrollment_states() {
            parts.push(format!("Include Enrollment States: {};", parameters::to_sentence(&states)));
        }
        let files_str = format!("{} ", files.names);
        parts.push(i18n::t(
            &locale,
            "account_reports.sis_exporter.reports",
            "Reports: %{files}",
            &[("files", &files_str)],
        ));
        parts.join(" ")
    } else {
        // StudentReports adds the include_deleted text in `initialize`,
        // before `report_extra_text` adds term and course.
        let student = matches!(
            kind,
            "zero_activity_csv" | "last_user_access_csv" | "last_enrollment_activity_csv"
        );
        let mut parts = Vec::new();
        if student && let Some(d) = parameters.include_deleted_label() {
            parts.push(d);
        }
        parts.push(parameters.term_label());
        if matches!(
            kind,
            "grade_export_csv"
                | "mgp_grade_export_csv"
                | "outcome_results_csv"
                | "student_assignment_outcome_map_csv"
        ) && let Some(d) = parameters.include_deleted_label()
        {
            parts.push(d);
        }
        if matches!(kind, "grade_export_csv" | "mgp_grade_export_csv")
            && let Some(l) = parameters.limiting_period_label()
        {
            parts.push(l);
        }
        if kind == "outcome_results_csv"
            && let Some(ord) = parameters.order()
        {
            parts.push(i18n::t(
                &locale,
                "account_reports.outcomes.order",
                "Order: %{order}",
                &[("order", ord)],
            ));
        }
        if kind == "zero_activity_csv"
            && let Some(start) = parameters.start
        {
            let s = parameters.format_time(start);
            parts.push(i18n::t(
                &locale,
                "account_reports.default.start_text",
                "Start At: %{start_at};",
                &[("start_at", &s)],
            ));
        }
        if student {
            let cl = parameters.course_label();
            if !cl.is_empty() {
                parts.push(cl.trim().to_owned());
            }
        }
        parts.join(" ")
    };

    let acct_name = owner.name.unwrap_or_default();
    let message = i18n::t(
        &locale,
        "account_reports.default.message",
        "%{type} report successfully generated with the following settings. Account: %{account}; %{options}",
        &[
            ("type", &localized_report_title),
            ("account", &acct_name),
            ("options", &extra_text),
        ],
    );
    let params = parameters.finish((!extra_text.is_empty()).then_some(extra_text.as_str()), &extra_pairs);
    let folder = files::get_or_create_unfiled_folder(pool, "Account", account, root, now).await?;
    let report_id = match queued {
        Some(id) => id,
        None => {
            db::accounts_ext_rows::insert_account_report(pool, account, user, kind, Some(&params), now)
                .await?
                .id
        }
    };
    let bytes = sis_files.as_ref().map_or(csv.as_bytes(), |f| f.bytes.as_slice());
    let bytes = grade_export.as_ref().map_or(bytes, |g| g.bytes.as_slice());
    let name = if multi {
        format!("{kind}_{}_{}.zip", now.format("%d_%b_%Y"), report_id)
    } else {
        format!(
            "{kind}_{}_{}{}-{}-{}.csv",
            now.format("%d_%b_%Y"),
            report_id,
            now.format("%Y%m%d"),
            std::process::id(),
            canvas_web_core::ctx::random_alnum(6)
        )
    };
    let result: Result<()> = async {
        let att_root = crate::job_handlers::attachment_root(pool, root).await?;
        let att = files::insert_attachment(
            pool,
            &files::NewAttachment {
                context_type: "Account",
                context_id: account,
                root_account_id: att_root,
                folder_id: Some(folder.id),
                user_id: Some(user),
                filename: &name,
                display_name: &name,
                content_type: if multi { "application/zip" } else { "text/csv" },
                uuid: &canvas_web_core::ctx::random_alnum(40),
                locked: false,
                file_state: "available",
                workflow_state: "processed",
                category: "uncategorized",
                namespace: Some(&format!("account_{att_root}")),
                size: Some(bytes.len() as i64),
                md5: Some(&file_store::md5_hex(bytes)),
                now,
            },
        )
        .await?;
        store.write(att.id, &name, bytes)?;
        let mut tx = pool.begin().await?;
        if let Some(grade) = &grade_export
            && queued.is_none()
        {
            for batch in &grade.batches {
                sqlx::query(
                    "INSERT INTO account_report_runners
                    (account_report_id,workflow_state,batch_items,created_at,updated_at,started_at,ended_at,job_ids)
                    VALUES($1,'completed',$2,$3,$4,CASE WHEN cardinality($2::varchar[])>0 THEN $3 END,$4,'{}')",
                )
                .bind(report_id)
                .bind(batch)
                .bind(now)
                .bind(Utc::now().naive_utc())
                .execute(&mut *tx)
                .await?;
            }
        }
        if !multi {
            file_store::enqueue_infer_encoding(&mut tx, att.id, shard, now)
                .await
                .map_err(|e| format!("encoding job: {e:?}"))?;
        }
        let n = sqlx::query(
            "UPDATE account_reports SET attachment_id=$2,workflow_state='complete',progress=100,
            message=$3,current_line=$4,total_lines=$5,start_at=$6,end_at=$7,updated_at=$7,parameters=$8
            WHERE id=$1 AND workflow_state=$9",
        )
        .bind(report_id)
        .bind(att.id)
        .bind(&message)
        .bind(
            if matches!(kind, "outcome_results_csv" | "student_assignment_outcome_map_csv") {
                count.max(1) + 1
            } else {
                count + 1
            },
        )
        .bind(
            matches!(
                kind,
                "outcome_results_csv"
                    | "student_assignment_outcome_map_csv"
                    | "public_courses_csv"
                    | "recently_deleted_courses_csv"
                    | "course_storage_csv"
                    | "unpublished_courses_csv"
                    | "last_user_access_csv"
            )
            .then_some(count)
            .or_else(|| {
                grade_export
                    .as_ref()
                    .filter(|g| compiling || !g.batches.is_empty())
                    .map(|g| g.total)
            }),
        )
        .bind(now)
        .bind(Utc::now().naive_utc())
        .bind(params)
        .bind(if compiling {
            "compiling"
        } else if queued.is_some() {
            "running"
        } else {
            "created"
        })
        .execute(&mut *tx)
        .await?;
        if n.rows_affected() != 1 {
            return Err("report stopped".into());
        }
        tx.commit().await?;
        if !parameters.enabled("skip_message") {
            worker::notify(pool, report_id, account, root, user, Some(att.id), &message, &locale, now).await?;
        }
        Ok(())
    }
    .await;
    if let Err(error) = result {
        let title_en = account_report_title(kind);
        let fail_msg = i18n::t_inferred(
            &locale,
            "Generating the report, %{title}, failed.",
            &[("title", &title_en)],
        );
        let fail_text = i18n::t_inferred(
            &locale,
            "Failed, the report failed to generate a file. Please try again.",
            &[],
        );
        let fail_params = parameters.finish(Some(&fail_text), &[]);
        sqlx::query(
            "UPDATE account_reports SET workflow_state='error',message=$2,parameters=$3,progress=100,end_at=now(),updated_at=now()
                     WHERE id=$1 AND workflow_state='created'",
        )
        .bind(report_id)
        .bind(&fail_msg)
        .bind(&fail_params)
        .execute(pool)
        .await?;
        if !parameters.enabled("skip_message") {
            let _ = worker::notify(pool, report_id, account, root, user, None, &fail_msg, &locale, now).await;
        }
        return Err(format!("report {} failed: {error}", report_id).into());
    }
    Ok(report_id)
}
