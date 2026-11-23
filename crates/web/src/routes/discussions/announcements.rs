//! `AnnouncementsApiController` (`GET /api/v1/announcements`,
//! `POST /api/v1/courses/:course_id/announcements/:announcement_id/accessibility/{scan,queue_scan}`)
//! and `AnnouncementsController#show` (`GET /courses/:course_id/announcements/:id` redirect).

use std::collections::BTreeSet;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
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
use chrono::{Duration, NaiveTime};
use serde_json::{Value, json};

use super::super::courses::{Outcome, english_context, ruby_array, unauthorized};
use super::{
    ContextParam, DiscPerm, check_prereqs, encryption_key, include_list, jwt_encryption_key,
    page_offset, parse_date_or_iso, parse_local_id, resolve_context, view,
};
use crate::api::{self, ApiError, Call, Fallback, Page};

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
        let cid = parse_local_id(rest, "non-numeric course context_code")?;
        course_ids.push(cid);
    }

    // 2. get_dates
    let now = call.ctx.clock.now_naive();
    let start_date = if let Some(s) = call.params.get("start_date").filter(|s| !s.is_empty()) {
        match parse_date_or_iso(s, false) {
            Some(dt) => dt,
            None => {
                return Ok(call
                    .enc
                    .render(StatusCode::BAD_REQUEST, json!({ "message": "Invalid start_date" })));
            }
        }
    } else {
        (now - Duration::days(14))
            .date()
            .and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap())
    };

    let end_date = if let Some(s) = call.params.get("end_date").filter(|s| !s.is_empty()) {
        match parse_date_or_iso(s, true) {
            Some(dt) => dt,
            None => {
                return Ok(call
                    .enc
                    .render(StatusCode::BAD_REQUEST, json!({ "message": "Invalid end_date" })));
            }
        }
    } else {
        start_date + Duration::days(28)
    };

    let available_after_raw = call.params.get("available_after");
    let available_after_dt = match available_after_raw {
        Some(s) if !s.is_empty() => parse_date_or_iso(s, false),
        _ => None,
    };
    if available_after_raw.is_some() && available_after_dt.is_none() {
        return Err(Fallback("announcements unparsed available_after"));
    }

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
        available_after_dt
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
    let pre_page = Page::from_params(&call.params, usize::MAX / 4)
        .ok_or(Fallback("invalid pagination"))?;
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

    let page = Page::from_params(&call.params, total as usize)
        .ok_or(Fallback("invalid pagination"))?;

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
/// handles 401/404/403 in Rust, falls back to Rails for the actual Ruby rule engine scan.
pub(crate) async fn accessibility_scan(
    call: Call,
    course_raw: String,
    ann_raw: String,
    _queued: bool,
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
    let ann_id = parse_local_id(&ann_raw, "non-numeric announcement_id")?;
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
    let course_target = Target::load(env, ContextRef::Course(ctx.id()))
        .await?
        .ok_or(Fallback("a11y course target missing"))?;
    let account_id = match &ctx {
        super::ResolvedContext::Course(c) => c.account_id,
        _ => unreachable!(),
    };
    let account_target = Target::load(env, ContextRef::Account(account_id))
        .await?
        .ok_or(Fallback("a11y account target missing"))?;
    let enabled = (env.feature_enabled(&account_target, "a11y_checker").await?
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

    Err(Fallback("accessibility ResourceScannerService"))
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
        return Err(Fallback("announcements#show unauthenticated redirect"));
    }
    super::super::courses::english(&call, lang.as_deref()).await?;
    let ctx = match resolve_context(&call, &ContextParam::Course(course_raw)).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let id = parse_local_id(&id_raw, "non-numeric announcement id")?;
    let loc = format!("{}/courses/{}/discussion_topics/{id}", call.origin, ctx.id());
    let mut res = Response::new(axum::body::Body::from(format!(
        "<html><body>You are being <a href=\"{loc}\">redirected</a>.</body></html>"
    )));
    *res.status_mut() = StatusCode::FOUND;
    res.headers_mut().insert(
        header::LOCATION,
        HeaderValue::from_str(&loc).map_err(|_| Fallback("invalid redirect header"))?,
    );
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    Ok(res)
}
