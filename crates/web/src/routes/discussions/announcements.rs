//! `AnnouncementsApiController` (`GET /api/v1/announcements`,
//! `POST /api/v1/courses/:course_id/announcements/:announcement_id/accessibility/{scan,queue_scan}`)
//! and `AnnouncementsController#show` (`GET /courses/:course_id/announcements/:id` redirect).

use std::collections::BTreeSet;

use axum::http::StatusCode;
use canvas_db::discussions_store::{self as ddb, AnnouncementsQuery};
use canvas_db::feature_flags::ContextRef;
use canvas_db::serializer_rows as sdb;
use canvas_flags::{Lookup, Target};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::files_facts::FilesScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::discussion::{
    DiscussionNeed, DiscussionRows, DiscussionView, TopicArgs,
};
use chrono::{Duration, NaiveDateTime, TimeZone, Utc};
use serde_json::{Map, Value, json};

use super::super::courses::{Outcome, english_context, ruby_array, unauthorized};
use super::a11y_rules;
use super::{
    ContextParam, DiscPerm, check_prereqs, encryption_key, include_list, jwt_encryption_key,
    page_offset, parse_date_or_iso, parse_local_id, resolve_context, view,
};
use crate::api::{self, ApiError, Call, Fallback, Page};

const MAX_A11Y_HTML_SIZE: usize = 125 * 1024;

const SKIP_SECTION_PERMS: &[&str] = &[
    "read_as_admin",
    "manage_grades",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

/// `AnnouncementsApiController#index` (`GET /api/v1/announcements`).
pub(crate) async fn index(call: Call, lang: Option<String>) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();

    // 1. parse_context_codes
    let raw_codes = ruby_array(&call.params, "context_codes").unwrap_or_default();
    if raw_codes.is_empty() {
        return Ok(call
            .enc
            .render(StatusCode::BAD_REQUEST, json!({ "message": "Missing context_codes" })));
    }
    let mut course_ids = Vec::with_capacity(raw_codes.len());
    for code in &raw_codes {
        let Some(rest) = code.strip_prefix("course_") else {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Invalid context_codes; only `course` codes are supported" }),
            ));
        };
        let cid = parse_local_id(rest)?;
        course_ids.push(cid);
    }

    // 2. get_dates
    let now = call.ctx.clock.now_naive();
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let start_date = if let Some(s) = call.params.get("start_date").filter(|s| !s.trim().is_empty()) {
        match parse_date_or_iso(&zone, s, false, now)? {
            Some(dt) => dt,
            None => {
                return Ok(call
                    .enc
                    .render(StatusCode::BAD_REQUEST, json!({ "message": "Invalid start_date" })));
            }
        }
    } else {
        // `14.days.ago.beginning_of_day`
        zone.beginning_of_day_utc(zone.today(now) - Duration::days(14))
    };

    let end_date = if let Some(s) = call.params.get("end_date").filter(|s| !s.trim().is_empty()) {
        match parse_date_or_iso(&zone, s, true, now)? {
            Some(dt) => dt,
            None => {
                return Ok(call
                    .enc
                    .render(StatusCode::BAD_REQUEST, json!({ "message": "Invalid end_date" })));
            }
        }
    } else {
        // `@start_date + 28.days`, the same wall time 28 days on
        zone.local_to_utc(zone.utc_to_local(start_date) + Duration::days(28))
    };

    let available_after_raw = call.params.get("available_after");

    // 3. api_find_all(Course, @course_ids)
    let unique_cids: Vec<i64> = course_ids
        .iter()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let courses = sdb::courses(pool, &unique_cids).await?;
    if courses.len() != unique_cids.len() {
        return Ok(call.error(ApiError::NotFound));
    }
    for c in &courses {
        english_context(&call, c).await?;
    }

    // 4. Policy checks across all listed courses
    let mut gscope = GroupScope {
        users: vec![UserId(me)],
        courses: unique_cids.iter().copied().map(CourseId).collect(),
        ..GroupScope::default()
    };
    for c in &courses {
        gscope
            .accounts
            .extend([AccountId(c.account_id), AccountId(c.root_account_id)]);
    }
    let mut perm = DiscPerm::load(
        &call,
        &gscope,
        &CourseworkScope::default(),
        &FilesScope::default(),
    )
    .await?;

    let full_obs_courses = ddb::user_is_observing_full_course(pool, me, &unique_cids).await?;
    let (include_unpublished, show_expired, skip_section_filtering) = perm
        .ask(|p| {
            let inc_unpub = unique_cids
                .iter()
                .all(|cid| p.grants(&p.facts.courses[&CourseId(*cid)], Some(UserId(me)), "view_unpublished_items"));
            let show_exp = unique_cids
                .iter()
                .all(|cid| p.grants(&p.facts.courses[&CourseId(*cid)], Some(UserId(me)), "moderate_forum"));
            let skip_sec = unique_cids.iter().all(|cid| {
                let c = &p.facts.courses[&CourseId(*cid)];
                SKIP_SECTION_PERMS
                    .iter()
                    .any(|r| p.grants(c, Some(UserId(me)), r))
                    || full_obs_courses.contains(cid)
            });
            (inc_unpub, show_exp, skip_sec)
        })
        .await?;

    let active_only = call.params.boolean("active_only");
    let latest_only = call.params.boolean("latest_only");
    let effective_available_after = if available_after_raw.is_some() && !show_expired {
        available_after_raw
    } else {
        None
    };

    // 5. Compute ungraded discussion visibility if section filtering applies
    let mut user_and_observed = vec![me];
    let mut visible_ungraded_ids = vec![];
    if !skip_section_filtering {
        let obs = ddb::user_observer_associated_ids(pool, me, &unique_cids).await?;
        for (_, sid) in obs {
            if !user_and_observed.contains(&sid) {
                user_and_observed.push(sid);
            }
        }
        visible_ungraded_ids =
            ddb::ungraded_discussion_topics_visible(pool, &user_and_observed, &unique_cids).await?;
    }

    // 6. Query announcements + paginate
    // `Folio::InvalidPage` for a page below 1 is the API's 404
    let Some(pre_page) = Page::from_params(&call.params, usize::MAX / 4) else {
        return Ok(call.error(ApiError::Status(axum::http::StatusCode::NOT_FOUND)));
    };
    let (rows_page, total) = ddb::list_announcements(
        pool,
        &AnnouncementsQuery {
            course_ids: &unique_cids,
            include_unpublished,
            active_only,
            latest_only,
            start_date,
            end_date,
            available_after: effective_available_after,
            now,
            skip_section_filtering,
            viewer_id: me,
            visible_ungraded_topic_ids: &visible_ungraded_ids,
            full_course_observer_course_ids: &full_obs_courses,
            user_and_observed_ids: &user_and_observed,
            limit: pre_page.per_page,
            offset: page_offset(&pre_page),
        },
    )
    .await?;

    let page = Page { total: total as i64, ..pre_page };

    let includes = include_list(&call.params);
    let include_sections = includes.iter().any(|s| s == "sections");
    let include_sections_user_count = includes.iter().any(|s| s == "sections_user_count");
    let text_only = call.params.boolean("text_only");

    // 7. Serialize topics (filtering by `topic.visible_for?(user)` as `discussion_topics_api_json` does)
    let topic_ids: Vec<i64> = rows_page.iter().map(|t| t.id).collect();
    let mut out = Vec::with_capacity(topic_ids.len());
    if !topic_ids.is_empty() {
        let drows = DiscussionRows::load(
            pool,
            &DiscussionNeed {
                topics: topic_ids.clone(),
                viewer: Some(me),
                include_assignment: false,
                include_sections,
                include_sections_user_count,
                batch_mode: true,
                include_context_enrollment_feed_code: true,
                ..DiscussionNeed::default()
            },
            call.ctx.domain_root_account.id,
            now,
        )
        .await?;
        let (gs, cw, fs) = drows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
        let mut dperm = DiscPerm::load(&call, &gs, &cw, &fs).await?;
        let enc_key = encryption_key(&call)?;
        let jwt_key = jwt_encryption_key()?;

        out = dperm
            .ask(|p| -> Result<Vec<Value>, Fallback> {
                let v = view(&call, p, &drows.base);
                let dv = DiscussionView {
                    view: &v,
                    rows: &drows,
                    encryption_key: enc_key,
                    jwt_key,
                };
                let mut res = Vec::with_capacity(topic_ids.len());
                for &tid in &topic_ids {
                    let dt = &p.facts.coursework.discussion_topics[&tid];
                    if !p.grants(dt, Some(UserId(me)), "read") {
                        continue;
                    }
                    let obj = dv.discussion_topic_api_json(
                        tid,
                        &TopicArgs {
                            context: None,
                            user_can_moderate: Some(false),
                            include_assignment: false,
                            include_context_code: true,
                            text_only,
                            include_sections,
                            include_sections_user_count,
                            batch_mode: true,
                            no_avatar_fallback: call.params.boolean("no_avatar_fallback"),
                            ..TopicArgs::default()
                        },
                    )?;
                    res.push(Value::Object(obj));
                }
                Ok(res)
            })
            .await??;
    }

    let link = page.link_header(&format!("{}/api/v1/announcements", call.origin), &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `AnnouncementsApiController#accessibility_scan` & `#accessibility_queue_scan`:
/// Ports `Accessibility::ResourceScannerService#call_sync` (via `canvas_a11y`)
/// and `#call` (via `canvas_jobs::ruby` enqueue of `scan_resource`).
pub(crate) async fn accessibility_scan(
    call: Call,
    course_raw: String,
    ann_raw: String,
    queued: bool,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let ctx = match resolve_context(&call, &ContextParam::Course(course_raw)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let ann_id = parse_local_id(&ann_raw)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(topic) = ddb::find_topic(pool, "Course", ctx.id(), ann_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if !topic.is_announcement() {
        return Ok(call.error(ApiError::NotFound));
    }
    let mut gscope = super::context_base_scope(&ctx, Some(me));
    gscope.users.push(UserId(me));
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &gscope, &cw, &FilesScope::default()).await?;
    let can_update = perm
        .ask(|p| {
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            p.grants(dt, Some(UserId(me)), "update")
        })
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }

    // Check `@context.a11y_checker_enabled?`
    let env = &perm.env;
    let course_target = Target::existing(env, ContextRef::Course(ctx.id())).await?;
    let (account_id, root_account_id) = match &ctx {
        super::ResolvedContext::Course(c) => (c.account_id, c.root_account_id),
        _ => unreachable!(),
    };
    let account_target = Target::existing(env, ContextRef::Account(account_id)).await?;
    let acct_a11y = env.feature_enabled(&account_target, "a11y_checker").await?;
    let enabled = (acct_a11y
        && env
            .lookup(&course_target, "a11y_checker_eap", Lookup::default())
            .await?
            .is_some()
        && env
            .feature_enabled(&course_target, "a11y_checker_eap")
            .await?)
        || env
            .feature_enabled(&account_target, "a11y_checker_ga1")
            .await?;
    if !enabled {
        return Ok(unauthorized(&call));
    }

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let to_gid = |id: i64| default_shard * 10_000_000_000_000 + id;

    if queued {
        let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
        if let Some(existing) = ddb::find_pending_announcement_a11y_scan(&mut tx, topic.id).await? {
            tx.commit().await?;
            return Ok(call.json(a11y_scan_json(&existing, topic.id, &[])?));
        }
        let scan = ddb::upsert_announcement_a11y_scan(
            &mut tx,
            ctx.id(),
            root_account_id,
            &topic,
            "queued",
            now,
        )
        .await?;
        let ivars = vec![(
            canvas_jobs::ruby::RubyValue::Str("resource".into()),
            canvas_jobs::ruby::RubyValue::ActiveRecord {
                class: "Announcement".into(),
                id: topic.id,
            },
        )];
        let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
            canvas_jobs::ruby::PerformableMethod::on_object(
                "Accessibility::ResourceScannerService",
                ivars,
                "scan_resource",
            )
            .kwarg(
                "scan",
                canvas_jobs::ruby::RubyValue::ActiveRecord {
                    class: "AccessibilityResourceScan".into(),
                    id: scan.id,
                },
            ),
        );
        let opts = canvas_jobs::ruby::RubyOptions {
            priority: canvas_jobs::queue::priority::LOW,
            strand: canvas_jobs::queue::Strand::N(
                "resource_accessibility_scan".into(),
                Some(to_gid(account_id).to_string()),
            ),
            singleton: Some(format!(
                "resource_accessibility_scan_{}_announcement",
                to_gid(topic.id)
            )),
            shard_id: shard_opt,
            ..canvas_jobs::ruby::RubyOptions::default()
        };
        canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
            .await
            .map_err(Fallback::after_write)?;
        tx.commit().await?;
        return Ok(call.json(a11y_scan_json(&scan, topic.id, &[]).map_err(Fallback::after_write)?));
    }

    // Synchronous scan (`call_sync`)
    let site_admin_id = env
        .site_admin_id
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let site_admin_target = Target::load(env, ContextRef::Account(site_admin_id))
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let ga2 = env
        .feature_enabled(&site_admin_target, "a11y_checker_ga2_features")
        .await?;
    let acct_stats = env
        .feature_enabled(&site_admin_target, "a11y_checker_account_statistics")
        .await?
        && (acct_a11y || ga2);

    let body_html = topic.message.as_deref().unwrap_or("");
    let checked = if body_html.len() > MAX_A11Y_HTML_SIZE { None } else { Some(canvas_a11y::check_content(body_html)) };
    let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
    let scan = ddb::upsert_announcement_a11y_scan(
        &mut tx,
        ctx.id(),
        root_account_id,
        &topic,
        "in_progress",
        now,
    )
    .await?;

    let (final_scan, issues) = if body_html.len() > MAX_A11Y_HTML_SIZE {
        let msg = "This content is too large to check. HTML body must not be greater than 125 KB.";
        let s = ddb::finish_announcement_a11y_scan(&mut tx, scan.id, "failed", 0, Some(msg), now)
            .await?;
        (s, vec![])
    } else {
        let checked = match checked {
            Some(Ok(c)) => c,
            Some(Err(u)) => {
                tx.commit().await.map_err(crate::api::Fallback::after_write)?;
                return Err(crate::routes::accessibility::check_raised(u));
            }
            None => unreachable!("the size check above"),
        };
        ddb::delete_rescannable_a11y_issues(&mut tx, scan.id).await?;
        if ga2 && !checked.is_empty() {
            let limit: i64 = canvas_db::settings::get(pool, "a11y_checker_course_issue_limit")
                .await?
                .and_then(|v| v.parse().ok())
                .unwrap_or(2500);
            let active = ddb::count_active_course_a11y_issues(&mut tx, ctx.id()).await?;
            if active + (checked.len() as i64) > limit {
                let s = ddb::finish_announcement_a11y_scan(
                    &mut tx,
                    scan.id,
                    "failed",
                    0,
                    Some("issue_limit_reached"),
                    now,
                )
                .await?;
                tx.commit().await?;
                return Ok(call.json(a11y_scan_json(&s, topic.id, &[]).map_err(Fallback::after_write)?));
            }
        }
        if let Some(report) = crate::routes::accessibility::path_error(pool, ctx.id(), scan.id, &checked, now).await? {
            let s = ddb::finish_announcement_a11y_scan(
                &mut tx,
                scan.id,
                "failed",
                0,
                Some(&report),
                now,
            )
            .await?;
            tx.commit().await?;
            return Ok(call.json(a11y_scan_json(&s, topic.id, &[]).map_err(Fallback::after_write)?));
        }
        for iss in &checked {
            let meta = json!({ "element": iss.element, "form": iss.form }).to_string();
            ddb::insert_announcement_a11y_issue(
                &mut tx,
                scan.id,
                ctx.id(),
                root_account_id,
                topic.id,
                iss.rule_id,
                &iss.path,
                &meta,
                now,
            )
            .await?;
        }
        let s = ddb::finish_announcement_a11y_scan(
            &mut tx,
            scan.id,
            "completed",
            checked.len() as i32,
            None,
            now,
        )
        .await?;
        if acct_stats {
            if let Some(stat_id) = ddb::upsert_and_queue_a11y_course_statistic(
                &mut tx,
                ctx.id(),
                root_account_id,
                now,
            )
            .await?
            {
                let delay_secs: i64 = canvas_db::settings::get(
                    pool,
                    "accessibility_course_statistics_calculation_delay",
                )
                .await?
                .and_then(|v| v.parse().ok())
                .unwrap_or(300);
                let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                    canvas_jobs::ruby::PerformableMethod::on_class(
                        "Accessibility::CourseStatisticCalculatorService",
                        "perform_calculation",
                    )
                    .arg(canvas_jobs::ruby::RubyValue::Int(stat_id)),
                );
                let opts = canvas_jobs::ruby::RubyOptions {
                    strand: canvas_jobs::queue::Strand::N(
                        "accessibility_course_statistics".into(),
                        Some(to_gid(account_id).to_string()),
                    ),
                    singleton: Some(format!("accessibility_course_statistics_{}", to_gid(ctx.id()))),
                    run_at: Some(now + Duration::seconds(delay_secs)),
                    shard_id: shard_opt,
                    ..canvas_jobs::ruby::RubyOptions::default()
                };
                canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
        let active_issues = ddb::list_active_a11y_scan_issues(&mut tx, scan.id).await?;
        (s, active_issues)
    };

    tx.commit().await?;
    Ok(call.json(a11y_scan_json(&final_scan, topic.id, &issues).map_err(Fallback::after_write)?))
}

fn a11y_iso8601(t: NaiveDateTime) -> String {
    api::json::time(Utc.from_utc_datetime(&t))
}

fn a11y_scan_json(
    scan: &ddb::A11yScanRow,
    announcement_id: i64,
    issues: &[ddb::A11yIssueRow],
) -> Result<Value, Fallback> {
    a11y_scan_json_for(scan, announcement_id, true, issues)
}

fn a11y_scan_json_for(
    scan: &ddb::A11yScanRow,
    resource_id: i64,
    is_announcement: bool,
    issues: &[ddb::A11yIssueRow],
) -> Result<Value, Fallback> {
    let completed = scan.workflow_state == "completed";
    let mut issue_vals = Vec::new();
    if completed {
        for iss in issues {
            let meta: Value = serde_json::from_str(&iss.metadata)
                .expect("jsonb metadata::text is JSON");
            let rule = a11y_rules::RULES.iter().find(|r| r.id == iss.rule_type);
            let why = match rule.and_then(|r| r.why.as_ref()) {
                None => Value::Null,
                Some(a11y_rules::Text::One(s)) => json!(s),
                Some(a11y_rules::Text::Many(v)) => json!(v),
            };
            issue_vals.push(json!({
                "id": iss.id,
                "rule_id": iss.rule_type,
                "element": meta.get("element").cloned().unwrap_or(Value::Null),
                "display_name": rule.and_then(|r| r.display_name),
                "message": rule.and_then(|r| r.message),
                "why": why,
                "path": iss.node_path,
                "issue_url": rule.and_then(|r| r.link),
                "form": meta.get("form").cloned().unwrap_or(Value::Null),
            }));
        }
    }
    let (res_type, res_path) = if is_announcement {
        ("Announcement", "announcements")
    } else {
        ("DiscussionTopic", "discussion_topics")
    };
    let mut h = Map::new();
    h.insert("id".into(), json!(scan.id));
    h.insert("resource_id".into(), json!(resource_id));
    h.insert("resource_type".into(), json!(res_type));
    h.insert("resource_name".into(), json!(scan.resource_name));
    h.insert(
        "resource_workflow_state".into(),
        json!(scan.resource_workflow_state),
    );
    h.insert(
        "resource_updated_at".into(),
        json!(scan.resource_updated_at.map(a11y_iso8601).unwrap_or_default()),
    );
    h.insert(
        "resource_url".into(),
        json!(format!("/courses/{}/{res_path}/{resource_id}", scan.course_id)),
    );
    h.insert("resource_scan_path".into(), Value::Null);
    h.insert("workflow_state".into(), json!(scan.workflow_state));
    h.insert(
        "error_message".into(),
        json!(scan.error_message.as_deref().unwrap_or("")),
    );
    h.insert(
        "issue_count".into(),
        json!(if completed { scan.issue_count } else { 0 }),
    );
    h.insert("issues".into(), Value::Array(issue_vals));
    Ok(Value::Object(h))
}

pub(crate) async fn topic_checker_enabled(
    env: &canvas_flags::Env<'_>,
    course_id: i64,
    account_id: i64,
) -> Result<(bool, bool), Fallback> {
    let course_target = Target::existing(env, ContextRef::Course(course_id)).await?;
    let account_target = Target::existing(env, ContextRef::Account(account_id)).await?;
    let acct_a11y = env.feature_enabled(&account_target, "a11y_checker").await?;
    let enabled = (acct_a11y
        && env
            .lookup(&course_target, "a11y_checker_eap", Lookup::default())
            .await?
            .is_some()
        && env
            .feature_enabled(&course_target, "a11y_checker_eap")
            .await?)
        || env
            .feature_enabled(&account_target, "a11y_checker_ga1")
            .await?;
    Ok((enabled, acct_a11y))
}

/// Queue the same resource scan from the explicit API and Scannable's after_commit.
pub(crate) async fn queue_topic_scan(
    pool: &canvas_db::PgPool,
    topic: &ddb::TopicRow,
    account_id: i64,
    now: NaiveDateTime,
    local: bool,
) -> Result<ddb::A11yScanRow, Fallback> {
    let course_id = topic.context_id;
    let root_account_id = topic.root_account_id;
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let to_gid = |id: i64| default_shard * 10_000_000_000_000 + id;
    let is_ann = topic.is_announcement();
    let class_name = if is_ann { "Announcement" } else { "DiscussionTopic" };
    let slug = if is_ann { "announcement" } else { "discussion_topic" };

    let mut tx = pool.begin().await.map_err(crate::api::raised::db_err)?;
    if let Some(existing) = ddb::find_pending_topic_a11y_scan(&mut tx, topic.id, is_ann).await? {
        tx.commit().await?;
        return Ok(existing);
    }
    let scan = ddb::upsert_topic_a11y_scan(&mut tx, course_id, root_account_id, topic, "queued", now).await?;
    let ivars = vec![(
        canvas_jobs::ruby::RubyValue::Str("resource".into()),
        canvas_jobs::ruby::RubyValue::ActiveRecord {
            class: class_name.into(),
            id: topic.id,
        },
    )];
    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
        canvas_jobs::ruby::PerformableMethod::on_object(
            "Accessibility::ResourceScannerService",
            ivars,
            "scan_resource",
        )
        .sender(if local { canvas_jobs::ruby::Sender::SelfObject } else { canvas_jobs::ruby::Sender::Bypass })
        .kwarg(
            "scan",
            canvas_jobs::ruby::RubyValue::ActiveRecord {
                class: "AccessibilityResourceScan".into(),
                id: scan.id,
            },
        ),
    );
    let opts = canvas_jobs::ruby::RubyOptions {
        priority: canvas_jobs::queue::priority::LOW,
        strand: canvas_jobs::queue::Strand::N(
            "resource_accessibility_scan".into(),
            Some(to_gid(account_id).to_string()),
        ),
        singleton: Some(format!("resource_accessibility_scan_{}_{slug}", to_gid(topic.id))),
        shard_id: shard_opt,
        ..canvas_jobs::ruby::RubyOptions::default()
    };
    canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    tx.commit().await?;
    Ok(scan)
}

/// `DiscussionTopicsApiController#accessibility_scan` & `#accessibility_queue_scan`.
pub(crate) async fn topic_accessibility_scan(
    call: Call,
    ctx_param: ContextParam,
    topic_raw: String,
    queued: bool,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = check_prereqs(&call, lang.as_deref()).await? {
        return Ok(res);
    }
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let (ctx, topic) = match super::entries::load_readable_topic(&call, &ctx_param, &topic_raw, me).await? {
        Ok(pair) => pair,
        Err(res) => return Ok(res),
    };
    let mut gscope = super::context_base_scope(&ctx, Some(me));
    gscope.users.push(UserId(me));
    let cw = CourseworkScope {
        discussion_topics: vec![topic.id],
        ..CourseworkScope::default()
    };
    let mut perm = DiscPerm::load(&call, &gscope, &cw, &FilesScope::default()).await?;
    let can_update = perm
        .ask(|p| {
            let dt = &p.facts.coursework.discussion_topics[&topic.id];
            p.grants(dt, Some(UserId(me)), "update")
        })
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }

    let (course_id, account_id, root_account_id) = match &ctx {
        super::ResolvedContext::Course(c) => (c.id, c.account_id, c.root_account_id),
        // `Group` does not define `a11y_checker_enabled?` in Rails.
        super::ResolvedContext::Group(_) => {
            return Err(Fallback::raised(
                "NoMethodError",
                "undefined method 'a11y_checker_enabled?' for an instance of Group".into(),
            ));
        }
    };

    let env = &perm.env;
    let (enabled, acct_a11y) = topic_checker_enabled(env, course_id, account_id).await?;
    if !enabled {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let to_gid = |id: i64| default_shard * 10_000_000_000_000 + id;
    let is_ann = topic.is_announcement();
    if queued {
        let scan = queue_topic_scan(pool, &topic, account_id, now, call.ctx.app.test_mode).await?;
        return Ok(call.json(
            a11y_scan_json_for(&scan, topic.id, is_ann, &[])
                .map_err(crate::api::Fallback::after_write)?,
        ));
    }

    let site_admin_id = env
        .site_admin_id
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let site_admin_target = Target::load(env, ContextRef::Account(site_admin_id))
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let ga2 = env
        .feature_enabled(&site_admin_target, "a11y_checker_ga2_features")
        .await?;
    let acct_stats = env
        .feature_enabled(&site_admin_target, "a11y_checker_account_statistics")
        .await?
        && (acct_a11y || ga2);

    let body_html = topic.message.as_deref().unwrap_or("");
    let checked = if body_html.len() > MAX_A11Y_HTML_SIZE { None } else { Some(canvas_a11y::check_content(body_html)) };
    let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
    let scan = ddb::upsert_topic_a11y_scan(&mut tx, course_id, root_account_id, &topic, "in_progress", now).await?;

    let (final_scan, issues) = if body_html.len() > MAX_A11Y_HTML_SIZE {
        let msg = "This content is too large to check. HTML body must not be greater than 125 KB.";
        let s = ddb::finish_topic_a11y_scan(&mut tx, scan.id, "failed", 0, Some(msg), now).await?;
        (s, vec![])
    } else {
        let checked = match checked {
            Some(Ok(c)) => c,
            Some(Err(u)) => {
                tx.commit().await.map_err(crate::api::Fallback::after_write)?;
                return Err(crate::routes::accessibility::check_raised(u));
            }
            None => unreachable!("the size check above"),
        };
        ddb::delete_rescannable_a11y_issues(&mut tx, scan.id).await?;
        if ga2 && !checked.is_empty() {
            let limit: i64 = canvas_db::settings::get(pool, "a11y_checker_course_issue_limit")
                .await?
                .and_then(|v| v.parse().ok())
                .unwrap_or(2500);
            let active = ddb::count_active_course_a11y_issues(&mut tx, course_id).await?;
            if active + (checked.len() as i64) > limit {
                let s = ddb::finish_topic_a11y_scan(
                    &mut tx,
                    scan.id,
                    "failed",
                    0,
                    Some("issue_limit_reached"),
                    now,
                )
                .await?;
                tx.commit().await?;
                return Ok(call.json(
                    a11y_scan_json_for(&s, topic.id, is_ann, &[])
                        .map_err(crate::api::Fallback::after_write)?,
                ));
            }
        }
        if let Some(report) = crate::routes::accessibility::path_error(pool, course_id, scan.id, &checked, now).await? {
            let s = ddb::finish_topic_a11y_scan(
                &mut tx,
                scan.id,
                "failed",
                0,
                Some(&report),
                now,
            )
            .await?;
            tx.commit().await?;
            return Ok(call.json(
                a11y_scan_json_for(&s, topic.id, is_ann, &[])
                    .map_err(crate::api::Fallback::after_write)?,
            ));
        }
        for iss in &checked {
            let meta = json!({ "element": iss.element, "form": iss.form }).to_string();
            ddb::insert_topic_a11y_issue(
                &mut tx,
                scan.id,
                course_id,
                root_account_id,
                topic.id,
                is_ann,
                iss.rule_id,
                &iss.path,
                &meta,
                now,
            )
            .await?;
        }
        let s = ddb::finish_topic_a11y_scan(
            &mut tx,
            scan.id,
            "completed",
            checked.len() as i32,
            None,
            now,
        )
        .await?;
        if acct_stats {
            if let Some(stat_id) = ddb::upsert_and_queue_a11y_course_statistic(
                &mut tx,
                course_id,
                root_account_id,
                now,
            )
            .await?
            {
                let delay_secs: i64 = canvas_db::settings::get(
                    pool,
                    "accessibility_course_statistics_calculation_delay",
                )
                .await?
                .and_then(|v| v.parse().ok())
                .unwrap_or(300);
                let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                    canvas_jobs::ruby::PerformableMethod::on_class(
                        "Accessibility::CourseStatisticCalculatorService",
                        "perform_calculation",
                    )
                    .arg(canvas_jobs::ruby::RubyValue::Int(stat_id)),
                );
                let opts = canvas_jobs::ruby::RubyOptions {
                    strand: canvas_jobs::queue::Strand::N(
                        "accessibility_course_statistics".into(),
                        Some(to_gid(account_id).to_string()),
                    ),
                    singleton: Some(format!("accessibility_course_statistics_{}", to_gid(course_id))),
                    run_at: Some(now + Duration::seconds(delay_secs)),
                    shard_id: shard_opt,
                    ..canvas_jobs::ruby::RubyOptions::default()
                };
                canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
        }
        let active_issues = ddb::list_active_a11y_scan_issues(&mut tx, scan.id).await?;
        (s, active_issues)
    };

    tx.commit().await?;
    Ok(call.json(
        a11y_scan_json_for(&final_scan, topic.id, is_ann, &issues)
            .map_err(crate::api::Fallback::after_write)?,
    ))
}

/// `AnnouncementsController#show` (`GET /courses/:course_id/announcements/:id`):
/// simple 302 redirect to `/courses/:course_id/discussion_topics/:id`.
pub(crate) async fn web_show(
    call: Call,
    course_raw: String,
    id_raw: String,
    lang: Option<String>,
) -> Outcome {
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    super::super::courses::english(&call, lang.as_deref()).await?;
    let ctx = match resolve_context(&call, &ContextParam::Course(course_raw)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let id = parse_local_id(&id_raw)?;
    let loc = format!("{}/courses/{}/discussion_topics/{id}", call.origin, ctx.id());
    let mut res = crate::redirect::found(&loc);
    res.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    res.headers_mut().insert(
        axum::http::header::PRAGMA,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    Ok(res)
}

/// `AnnouncementsController#show` (`GET /groups/:group_id/announcements/:id`):
/// simple 302 redirect to `/groups/:group_id/discussion_topics/:id`.
pub(crate) async fn web_group_show(
    call: Call,
    group_raw: String,
    id_raw: String,
    lang: Option<String>,
) -> Outcome {
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    super::super::courses::english(&call, lang.as_deref()).await?;
    let ctx = match resolve_context(&call, &ContextParam::Group(group_raw)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let id = parse_local_id(&id_raw)?;
    let loc = format!("{}/groups/{}/discussion_topics/{id}", call.origin, ctx.id());
    Ok(crate::routes::auth::login_redirect::no_cache(
        crate::redirect::found(&loc),
    ))
}

/// `AnnouncementsController#index` (`GET /accounts/:account_id/announcements`):
/// unauthorized users get 401 HTML; authorized requests hit Rails's Account
/// missing `announcements` association (500), so fall back to Rails.
pub(crate) async fn web_account_index(
    req: crate::page::Req,
    account_raw: String,
    headers: axum::http::HeaderMap,
) -> Result<axum::response::Response, Fallback> {
    let aid = crate::page::account_id_param(&req, &account_raw).await?;
    let shell = crate::page::Shell::load(&req).await?;
    let ctx = crate::page::AccountShell::load(&req, &shell, aid, &["read"]).await?;
    if !ctx.can("read") {
        let wrap = Box::new(move |p| crate::page::Page {
            js_env_from_view: true,
            ..ctx.page(p)
        });
        return crate::routes::groups_collab::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            wrap,
            None,
            Some("announcements"),
            false,
        )
        .await;
    }
    // `load_announcements`: `@context.announcements` is `AccountNotification`s
    crate::after_write::note_error_at(crate::page::error_pages::ErrorAt::new("Account", aid, Some("announcements")));
    Err(Fallback::raised(
        "NoMethodError",
        "undefined method 'grants_right?' for an instance of AccountNotification".into(),
    ))
}

/// `AnnouncementsController#show` (`GET /accounts/:account_id/announcements/:id`):
/// Rails raises 500 (no `account_discussion_topic_url`); logged-out redirects.
pub(crate) async fn web_account_show(call: Call) -> Outcome {
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    // `named_context_url(@context, :context_discussion_topic_url, ...)` for an account,
    // after `@active_tab = "announcements"`
    crate::after_write::note_error_at(crate::page::error_pages::ErrorAt { tab: Some("announcements"), ..Default::default() });
    Err(Fallback::raised(
        "NoMethodError",
        "undefined method 'account_discussion_topic_url' for an instance of AnnouncementsController".into(),
    ))
}
