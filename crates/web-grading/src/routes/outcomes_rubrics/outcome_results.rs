//! `OutcomeResultsController` (`app/controllers/outcome_results_controller.rb`).
//! - `GET  /api/v1/courses/{course_id}/outcome_rollups`
//! - `GET  /courses/{course_id}/outcome_rollups`
//! - `GET  /api/v1/courses/{course_id}/outcome_mastery_distribution`
//! - `GET  /api/v1/courses/{course_id}/outcome_results`
//! - `GET  /api/v1/courses/{course_id}/outcomes/{outcome_id}/contributing_scores`
//! - `POST /api/v1/courses/{course_id}/assign_outcome_order`

mod jobs;
pub use jobs::rollup_job;

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::outcomes_rubrics_rows::{
    self as db, AssignmentBriefRow, ContentTagRow, CourseRow, LearningOutcomeGroupRow,
    LearningOutcomeResultRow, LearningOutcomeRow, StudentRow,
};
use canvas_db::outcomes_rubrics_writes as writes;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;
use canvas_serializers::user::UserArgs;
use canvas_serializers::{Need, Rows, ProjectionError, View};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::common::{
    ContextObj, MasteryScaleOpts, Outcome, OutcomeCriterion, OutcomeJsonOpts, OutcomeRating, Perm,
    ScopeKind, apply_rating_defaults, can_edit_outcome, json_number_f64,
    jsonapi_meta, load_context, opt_str, opt_time, outcome_group_json, outcome_json,
    outcome_link_json, parse_id, reject, resolve_course_students,
    resolved_outcome_calculation_method, resolved_outcome_proficiency, scope_for_context,
    unauthorized,
};
use super::lmgb::load_lmgb_settings;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::AppState;

// ---- Route entrypoints ----

pub async fn rollups_api(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let wants_csv = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/csv"));
    let path_csv = req.uri().path().ends_with(".csv");
    api::serve(app, req, move |call| async move {
        if wants_csv || path_csv || call.params.get("format") == Some("csv") {
            return rollups_csv(call, course_id).await;
        }
        rollups(call, course_id).await
    })
    .await
}

pub async fn rollups_html_route(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    web_rollups(app, course_id, req, false).await
}

pub async fn rollups_csv_route(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    web_rollups(app, course_id, req, true).await
}

/// RequestError renders shared/errors/403_message in the course layout.
async fn rejected_rollups(
    mut req: crate::page::Req,
    headers: &axum::http::HeaderMap,
    id: i64,
    csv: bool,
    message: &str,
) -> Result<Response, Fallback> {
    use crate::page::{self, CourseShell, LoadOpts, Page, Shell, nav::esc};
    req.html_format = !csv;
    let shell = Shell::load(&req).await?;
    let opts = LoadOpts {
        defer_badge: csv,
        ..LoadOpts::default()
    };
    let course = CourseShell::load_opts(&req, &shell, id, &[], opts).await?;
    let locale = shell.locale.as_str();
    let title = crate::i18n::t_inferred(locale, "Access Denied", &[]);
    let explanation = crate::i18n::t_inferred(locale, "You don't have permission to access this resource.", &[]);
    let error = crate::i18n::t(locale, "shared.errors.403_message.error", "Error:", &[]);
    let content = format!(
        r#"<div class="ic-Error-page">
  <img class="ic-Error-img" role="presentation" alt="" aria-hidden="true" src="/images/401_permissions.svg">
  <h1>{}</h1>
  <p>{}</p>
    <p>{} {}</p>
</div>"#,
        esc(&title),
        esc(&explanation),
        esc(&error),
        esc(message)
    );
    let nf = page::error_pages::NotFound {
        layout: Some(Box::new(move |_| course.page(Page {
            title: Some(title),
            body_classes: vec!["full-width"],
            context_in_env: true,
            content,
            ..Page::default()
        }))),
        ..Default::default()
    };
    page::error_pages::render_unreported(&mut req, Some(&shell), headers, nf, StatusCode::FORBIDDEN).await
}

async fn web_rollups(app: AppState, course_id: String, req: Request, csv: bool) -> Response {
    use crate::page::error_pages::{self, ErrorAt};
    use crate::routes::auth::login_redirect::cache_buster;
    let wants_json = crate::routes::inbox::wants_json(&req);
    let xhr = crate::routes::inbox::is_xhr(&req);
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve(app, req, move |call| async move {
        let accept = parts
            .headers
            .get(header::ACCEPT)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        let csv = csv
            || accept.contains("text/csv")
            || parts.uri.path().ends_with(".csv")
            || call.params.get("format") == Some("csv");
        let json = wants_json || call.params.get("format") == Some("json");
        if !matches!(call.ctx.login.as_ref().map(|l| &l.source), Some(crate::Source::Session)) {
            if csv {
                return Ok((StatusCode::UNAUTHORIZED, "Unauthenticated").into_response());
            }
            return Err(Fallback::LOGIN_REQUIRED);
        }
        // require_outcome_context and the user filters run before respond_to.
        let action = if csv || json {
            ResultsAction::Rollups
        } else {
            ResultsAction::Unsupported
        };
        let setup = match setup_outcome_results(&call, &course_id, None, action).await? {
            Ok(setup) => setup,
            Err(res) if res.status() == StatusCode::FORBIDDEN && !json => {
                let Some(id) = crate::api::find::course_id_in(&call.ctx, &course_id).await? else {
                    return Ok(res);
                };
                let req = crate::page::Req::from_parts(call.ctx, &parts);
                if let Some(rejection) = res.extensions().get::<super::common::Rejection>() {
                    return rejected_rollups(req, &parts.headers, id, csv, &rejection.0).await;
                }
                let mut page =
                    error_pages::render_unauthorized(req, &parts.headers, ErrorAt::new("Course", id, None)).await?;
                *page.status_mut() = StatusCode::FORBIDDEN;
                return Ok(page);
            }
            Err(res) => return Ok(res),
        };
        let res = if csv {
            csv_response(call, setup).await?
        } else if json {
            rollups_response(call, setup).await?
        } else {
            return error_pages::not_acceptable_after_write(
                call.ctx,
                &parts,
                ErrorAt::new("Course", setup.course.id, None),
            )
            .await
            .map_err(Fallback::after_write);
        };
        Ok(cache_buster(xhr, res))
    })
    .await
}

pub async fn index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| index_action(call, course_id)).await
}

pub async fn mastery_distribution(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        mastery_distribution_action(call, course_id)
    })
    .await
}

pub async fn contributing_scores(
    State(app): State<AppState>,
    Path((course_id, outcome_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        contributing_scores_action(call, course_id, outcome_id)
    })
    .await
}

/// `POST /api/v1/courses/{course_id}/assign_outcome_order`
/// Takes a raw JSON array body `[{"outcome_id": 1, "position": 0}, ...]`, so we parse the
/// body directly instead of going through `api::serve_json` (which expects a JSON object).
pub async fn outcome_order(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve_body(app, req, usize::MAX, None, move |call, body, _| async move {
        outcome_order_action(call, course_id, &body).await
    })
    .await
}

// ---- Shared controller state & before_actions ----

struct Setup {
    ctx: ContextObj,
    course: CourseRow,
    me: Option<UserId>,
    can_view_all_grades: bool,
    outcome_groups: Vec<LearningOutcomeGroupRow>,
    outcome_links: Vec<ContentTagRow>,
    outcomes: Vec<LearningOutcomeRow>,
    users: Vec<StudentRow>,
    all_users: Vec<StudentRow>,
    section_id: Option<i64>,
    mastery_scales_enabled: bool,
    scale_opts: Option<MasteryScaleOpts>,
    new_decaying_ff: bool,
    rollup_read_ff: bool,
    service_assignments: Vec<db::QuizLtiAssignment>,
    service_results: tokio::sync::OnceCell<Vec<LearningOutcomeResultRow>>,
}

fn validate_rollups_params(call: &Call) -> Option<Response> {
    if let Some(agg) = call.params.get("aggregate") {
        if agg != "course" {
            return Some(reject(
                call,
                StatusCode::BAD_REQUEST,
                "invalid aggregate parameter value",
            ));
        }
    }
    if let Some(stat) = call.params.get("aggregate_stat") {
        if !matches!(stat, "mean" | "median") {
            return Some(reject(
                call,
                StatusCode::BAD_REQUEST,
                "invalid aggregate_stat parameter value",
            ));
        }
    }
    if let Some(sort_by) = call.params.get("sort_by") {
        const SORTABLE: &[&str] = &[
            "student",
            "student_name",
            "student_sis_id",
            "student_integration_id",
            "student_login_id",
            "outcome",
            "contributing_score",
        ];
        if !SORTABLE.contains(&sort_by) {
            return Some(reject(
                call,
                StatusCode::BAD_REQUEST,
                "invalid sort_by parameter value",
            ));
        }
        if sort_by == "outcome" {
            match call.params.get("sort_outcome_id") {
                None => {
                    return Some(reject(
                        call,
                        StatusCode::BAD_REQUEST,
                        "missing required sort_outcome_id parameter value",
                    ));
                }
                Some(s) if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) => {
                    return Some(reject(
                        call,
                        StatusCode::BAD_REQUEST,
                        "invalid sort_outcome_id parameter value",
                    ));
                }
                _ => {}
            }
        }
        if sort_by == "contributing_score" {
            match call.params.get("sort_alignment_id") {
                None => {
                    return Some(reject(
                        call,
                        StatusCode::BAD_REQUEST,
                        "missing required sort_alignment_id parameter value",
                    ));
                }
                Some(s) => {
                    let ok = s.len() >= 3
                        && s.as_bytes()[0].is_ascii_uppercase()
                        && s.as_bytes()[1] == b'_'
                        && s.as_bytes()[2..].iter().all(|b| b.is_ascii_digit());
                    if !ok {
                        return Some(reject(
                            call,
                            StatusCode::BAD_REQUEST,
                            "invalid sort_alignment_id parameter value",
                        ));
                    }
                }
            }
        }
        if let Some(order) = call.params.get("sort_order") {
            if !matches!(order, "asc" | "desc") {
                return Some(reject(
                    call,
                    StatusCode::BAD_REQUEST,
                    "invalid sort_order parameter value",
                ));
            }
        }
    }
    None
}

fn validate_include_params(call: &Call) -> Option<Response> {
    let agg = call.params.get("aggregate");
    for inc in call.params.array("include") {
        match inc.as_str() {
            "courses" => {
                if agg != Some("course") {
                    return Some(reject(
                        call,
                        StatusCode::BAD_REQUEST,
                        "can't include courses unless aggregate is 'course'",
                    ));
                }
            }
            "users" => {
                if agg.is_some_and(|s| !s.is_empty()) {
                    return Some(reject(
                        call,
                        StatusCode::BAD_REQUEST,
                        "can't include users unless aggregate is not set",
                    ));
                }
            }
            "outcomes"
            | "outcome_groups"
            | "outcome_links"
            | "outcome_paths"
            | "alignments"
            | "outcomes.alignments"
            | "assignments"
            | "alignment_distributions" => {}
            other => {
                return Some(reject(
                    call,
                    StatusCode::BAD_REQUEST,
                    format!("invalid include: {other}"),
                ));
            }
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq)]
enum ResultsAction {
    Rollups,
    Distribution,
    Results,
    Unsupported,
}

async fn setup_outcome_results(
    call: &Call,
    raw_course_id: &str,
    route_outcome_id: Option<&str>,
    action: ResultsAction,
) -> Result<Result<Setup, Response>, Fallback> {
    let ctx = match load_context(call, ScopeKind::Course, Some(raw_course_id)).await? {
        Ok(c) => c,
        Err(res) => return Ok(Err(res)),
    };
    let course = ctx.course().unwrap().clone();
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    if me.is_none() {
        return Ok(Err(unauthorized(call)));
    }
    let mut scope = scope_for_context(&ctx, me);
    let mut perm = Perm::load(call, scope.clone(), &OutcomesRubricsScope::default()).await?;
    let pool = call.ctx.app.db.default_pool();

    // require_outcome_context
    let can_view_all = perm
        .context_grants_any(&ctx, me, &["manage_grades", "view_all_grades"])
        .await?;

    let raw_user_ids = call.params.array("user_ids");
    let mut sis_lookups: Vec<String> = Vec::new();
    for u in &raw_user_ids {
        if let Some(sis) = u.strip_prefix("sis_user_id:") {
            sis_lookups.push(sis.to_string());
        }
    }
    let sis_map: HashMap<String, i64> = if sis_lookups.is_empty() {
        HashMap::new()
    } else {
        canvas_db::outcomes_rubrics_writes::user_ids_by_sis_user_ids(
            pool,
            course.root_account_id,
            &sis_lookups,
        )
        .await?
        .into_iter()
        .collect()
    };
    let resolve_user_id = |s: &str| -> Result<i64, Fallback> {
        if let Some(sis) = s.strip_prefix("sis_user_id:") {
            Ok(sis_map.get(sis).copied().unwrap_or(-1))
        } else {
            parse_id(s)
        }
    };

    if !can_view_all {
        if !call.params.has("user_ids") {
            return Ok(Err(reject(
                call,
                StatusCode::FORBIDDEN,
                "users not specified and no access to all grades",
            )));
        }
        // Mirror `Api.map_ids(user_id_params, users_for_outcome_context, ...)`:
        // numeric IDs pass straight through, while `sis_user_id:` lookups only
        // match students visible in `users_for_outcome_context`.
        let visible_ids: Option<HashSet<i64>> = if sis_lookups.is_empty() {
            None
        } else {
            let vis = resolve_course_students(call, &mut perm, &ctx, course.id, me, None).await?;
            Some(vis.into_iter().map(|u| u.id).collect())
        };
        let mut uids = Vec::new();
        for s in &raw_user_ids {
            if let Some(sis) = s.strip_prefix("sis_user_id:") {
                if let Some(&uid) = sis_map.get(sis) {
                    if visible_ids.as_ref().is_none_or(|v| v.contains(&uid)) {
                        uids.push(uid);
                    }
                }
            } else {
                uids.push(parse_id(s)?);
            }
        }
        uids.sort_unstable();
        uids.dedup();
        let enrollments = db::course_user_enrollments(pool, course.id, &uids).await?;
        let enrolled_users: HashSet<i64> = enrollments.iter().map(|(_, u)| *u).collect();
        if enrolled_users.len() != uids.len() {
            return Ok(Err(reject(
                call,
                StatusCode::BAD_REQUEST,
                "specified users not enrolled",
            )));
        }
        scope.enrollments = enrollments.iter().map(|(eid, _)| *eid).collect();
        let mut perm2 = Perm::load(call, scope.clone(), &OutcomesRubricsScope::default()).await?;
        let all_readable = perm2
            .ask(|p| {
                enrollments.iter().all(|(eid, _)| {
                    p.facts
                        .group_facts
                        .enrollments
                        .get(eid)
                        .is_some_and(|e| p.grants(e, me, "read_grades"))
                })
            })
            .await?;
        if !all_readable {
            return Ok(Err(reject(
                call,
                StatusCode::FORBIDDEN,
                "not authorized to read grades for specified users",
            )));
        }
    }

    if matches!(action, ResultsAction::Rollups | ResultsAction::Unsupported) {
        if let Some(res) = validate_rollups_params(call) {
            return Ok(Err(res));
        }
    }
    if let Some(res) = validate_include_params(call) {
        return Ok(Err(res));
    }

    // require_outcomes
    if call.params.has("outcome_ids") && call.params.has("outcome_group_id") {
        return Ok(Err(reject(
            call,
            StatusCode::BAD_REQUEST,
            "can't filter by both outcome_ids and outcome_group_id",
        )));
    }
    let outcome_groups = db::list_context_outcome_groups(pool, Some(("Course", course.id))).await?;
    let group_id_set: HashSet<i64> = outcome_groups.iter().map(|g| g.id).collect();

    let (outcome_links, outcomes) = if let Some(oid_str) = route_outcome_id {
        let oid = api::paginate::ruby_to_i(oid_str);
        let links = db::course_outcome_links_by_outcome_ids(pool, course.id, &[oid]).await?;
        let oids: Vec<i64> = links.iter().filter_map(|l| l.content_id).collect();
        let outcomes = load_outcomes_in_link_order(pool, &links, &oids).await?;
        if outcomes.is_empty() {
            return Ok(Err(reject(
                call,
                StatusCode::BAD_REQUEST,
                "outcome not found in this context",
            )));
        }
        (links, outcomes)
    } else if let Some(gid_str) = call.params.get("outcome_group_id") {
        let gid = api::paginate::ruby_to_i(gid_str);
        if !group_id_set.contains(&gid) {
            return Ok(Err(reject(
                call,
                StatusCode::BAD_REQUEST,
                "can only include an outcome group id in the outcome context",
            )));
        }
        let links = db::course_outcome_links_by_group_id(pool, gid).await?;
        let oids: Vec<i64> = links.iter().filter_map(|l| l.content_id).collect();
        let outcomes = load_outcomes_in_link_order(pool, &links, &oids).await?;
        (links, outcomes)
    } else if call.params.has("outcome_ids") {
        let mut req_oids: Vec<i64> = call
            .params
            .array("outcome_ids")
            .iter()
            .map(|s| api::paginate::ruby_to_i(s))
            .collect();
        req_oids.sort_unstable();
        req_oids.dedup();
        let links = db::course_outcome_links_by_outcome_ids(pool, course.id, &req_oids).await?;
        let oids: Vec<i64> = links.iter().filter_map(|l| l.content_id).collect();
        let outcomes = load_outcomes_in_link_order(pool, &links, &oids).await?;
        if outcomes.len() != req_oids.len() {
            return Ok(Err(reject(
                call,
                StatusCode::BAD_REQUEST,
                "can only include id's of outcomes in the outcome context",
            )));
        }
        (links, outcomes)
    } else {
        let gids: Vec<i64> = outcome_groups.iter().map(|g| g.id).collect();
        let uid = me.map(|u| u.0).unwrap_or(0);
        let mut ordered =
            db::course_outcome_links_with_ordering(pool, course.id, &gids, uid).await?;
        let oids: Vec<i64> = ordered.iter().filter_map(|l| l.content_id).collect();
        let o_rows = db::outcomes_by_ids(pool, &oids).await?;
        let o_map: HashMap<i64, LearningOutcomeRow> =
            o_rows.into_iter().map(|o| (o.id, o)).collect();

        let arrangement = if let Some(u) = me {
            let lmgb = load_lmgb_settings(pool, u.0, course.id).await?;
            lmgb.get("outcome_arrangement")
                .and_then(Value::as_str)
                .map(str::to_string)
        } else {
            None
        };

        match arrangement.as_deref() {
            Some("alphabetical") => {
                ordered.sort_by(|a, b| {
                    let ta = a
                        .content_id
                        .and_then(|id| o_map.get(&id))
                        .map(|o| o.short_description.to_lowercase())
                        .unwrap_or_default();
                    let tb = b
                        .content_id
                        .and_then(|id| o_map.get(&id))
                        .map(|o| o.short_description.to_lowercase())
                        .unwrap_or_default();
                    ta.cmp(&tb)
                });
            }
            Some("custom") => {
                ordered.sort_by_key(|l| (l.user_position.unwrap_or(i32::MAX), l.id));
            }
            _ => {
                ordered.sort_by_key(|l| l.id);
            }
        }

        let links: Vec<ContentTagRow> = ordered
            .into_iter()
            .map(|l| ContentTagRow {
                id: l.id,
                content_id: l.content_id,
                content_type: l.content_type,
                context_id: l.context_id,
                context_type: l.context_type,
                title: l.title,
                tag: l.tag,
                tag_type: l.tag_type,
                learning_outcome_id: l.learning_outcome_id,
                context_code: l.context_code,
                mastery_score: l.mastery_score,
                rubric_association_id: l.rubric_association_id,
                workflow_state: l.workflow_state,
                associated_asset_id: l.associated_asset_id,
                associated_asset_type: l.associated_asset_type,
                root_account_id: l.root_account_id,
            })
            .collect();
        let outcomes: Vec<LearningOutcomeRow> = links
            .iter()
            .filter_map(|l| l.content_id.and_then(|id| o_map.get(&id).cloned()))
            .collect();
        (links, outcomes)
    };

    // require_users
    if call.params.has("user_ids") && call.params.has("section_id") {
        return Ok(Err(reject(
            call,
            StatusCode::BAD_REQUEST,
            "cannot specify both user_ids and section_id",
        )));
    }
    let section_id = if let Some(sid_str) = call.params.get("section_id") {
        let sid = api::paginate::ruby_to_i(sid_str);
        if db::find_course_section(pool, course.id, sid).await?.is_none() {
            return Ok(Err(reject(call, StatusCode::BAD_REQUEST, "invalid section id")));
        }
        Some(sid)
    } else {
        None
    };

    let mut users = resolve_course_students(call, &mut perm, &ctx, course.id, me, section_id).await?;
    if call.params.has("user_ids") {
        let mut wanted: Vec<i64> = Vec::new();
        for s in &raw_user_ids {
            wanted.push(resolve_user_id(s)?);
        }
        wanted.sort_unstable();
        wanted.dedup();
        let wanted_set: HashSet<i64> = wanted.iter().copied().collect();
        users.retain(|u| wanted_set.contains(&u.id));
        if users.len() != wanted.len() {
            return Ok(Err(reject(
                call,
                StatusCode::BAD_REQUEST,
                "can only include id's of users in the outcome context",
            )));
        }
    }

    // OutcomeResultsController#apply_sort_order
    if let Some(sb) = call.params.get("sort_by") {
        let desc = call.params.get("sort_order") == Some("desc");
        match sb {
            "student" | "student_name" => {
                users.sort_by(|a, b| {
                    let ka = if sb == "student" {
                        a.sortable_name.as_deref().unwrap_or("").to_lowercase()
                    } else {
                        a.name.as_deref().unwrap_or("").to_lowercase()
                    };
                    let kb = if sb == "student" {
                        b.sortable_name.as_deref().unwrap_or("").to_lowercase()
                    } else {
                        b.name.as_deref().unwrap_or("").to_lowercase()
                    };
                    ka.cmp(&kb).then(a.id.cmp(&b.id))
                });
                if desc {
                    users.reverse();
                }
            }
            "student_sis_id" | "student_integration_id" | "student_login_id" => {
                let ids: Vec<_> = users.iter().map(|u| u.id).collect();
                let ordered = canvas_db::graphql_people::users_in_pseudonym_order(
                    pool,
                    &ids,
                    course.root_account_id,
                    sb.trim_start_matches("student_"),
                    desc,
                )
                .await?;
                let positions: HashMap<_, _> = ordered.into_iter().enumerate().map(|(i, id)| (id, i)).collect();
                users.sort_by_key(|u| positions.get(&u.id).copied().unwrap_or(usize::MAX));
            }
            _ => {}
        }
    } else {
        users.sort_by_key(|u| u.id);
    }

    let mastery_scales_enabled = perm
        .account_feature_enabled(course.root_account_id, "account_level_mastery_scales")
        .await?
        || perm
            .account_feature_enabled(
                call.ctx.domain_root_account.id,
                "account_level_mastery_scales",
            )
            .await?;

    let service_assignments = if perm.course_feature_enabled(course.id, "outcome_service_results_to_canvas").await? {
        db::quiz_lti_assignments(pool, course.id, None).await?
    } else {
        vec![]
    };

    // Resolving an inherited scale can persist defaults on the root account.
    let needs_method = action == ResultsAction::Rollups
        || (action == ResultsAction::Results && call.params.array("include").iter().any(|i| i == "outcomes"));
    let scale_opts = if mastery_scales_enabled && (needs_method || action == ResultsAction::Distribution || !service_assignments.is_empty()) {
        let m = if needs_method {
            resolved_outcome_calculation_method(call, &perm, &ctx).await?
        } else {
            None
        };
        let prof = resolved_outcome_proficiency(call, &perm, &ctx).await?;
        Some(MasteryScaleOpts {
            calculation_method: m.as_ref().map(|x| x.calculation_method.clone()),
            calculation_int: m.and_then(|x| x.calculation_int),
            proficiency: prof,
        })
    } else {
        None
    };

    let new_decaying_ff = perm
        .account_feature_enabled(
            course.root_account_id,
            "outcomes_new_decaying_average_calculation",
        )
        .await?;
    let rollup_read_ff = perm.site_admin_feature_enabled("outcomes_rollup_read").await?;
    let all_users = users.clone();

    Ok(Ok(Setup {
        ctx,
        course,
        me,
        can_view_all_grades: can_view_all,
        outcome_groups,
        outcome_links,
        outcomes,
        users,
        all_users,
        section_id,
        mastery_scales_enabled,
        scale_opts,
        new_decaying_ff,
        rollup_read_ff,
        service_assignments,
        service_results: tokio::sync::OnceCell::new(),
    }))
}

async fn load_outcomes_in_link_order(
    pool: &canvas_db::PgPool,
    links: &[ContentTagRow],
    oids: &[i64],
) -> Result<Vec<LearningOutcomeRow>, Fallback> {
    let rows = db::outcomes_by_ids(pool, oids).await?;
    let map: HashMap<i64, LearningOutcomeRow> = rows.into_iter().map(|o| (o.id, o)).collect();
    Ok(links
        .iter()
        .filter_map(|l| l.content_id.and_then(|id| map.get(&id).cloned()))
        .collect())
}

// ============================================================================
// RollupScore calculation (`app/models/rollup_score.rb` & `rollup_score_aggregator_helper.rb`)
// ============================================================================

#[derive(Clone, Debug)]
struct ComputedRollupScore {
    outcome_id: i64,
    score: Option<f64>,
    count: usize,
    hide_points: bool,
    title: Option<String>,
    submitted_at: Option<NaiveDateTime>,
}

#[derive(Clone, Debug)]
struct ComputedRollup {
    user_id: i64,
    scores: Vec<ComputedRollupScore>,
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// OutcomeResultsController#fetch_and_convert_os_results. Distribution
/// and rollup calculations in one request share the unfiltered results.
async fn service_results(
    call: &Call,
    setup: &Setup,
    users: &[i64],
) -> Result<Vec<LearningOutcomeResultRow>, Fallback> {
    if setup.service_assignments.is_empty() || users.is_empty() {
        return Ok(vec![]);
    }
    let rows = setup.service_results.get_or_try_init(|| fetch_service_results(call, setup)).await?;
    let selected: HashSet<_> = users.iter().copied().collect();
    Ok(rows.iter().filter(|r| r.user_id.is_some_and(|u| selected.contains(&u))).cloned().collect())
}

async fn fetch_service_results(call: &Call, setup: &Setup) -> Result<Vec<LearningOutcomeResultRow>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut assignments = setup.service_assignments.clone();
    if !setup.can_view_all_grades {
        let [user] = setup.users.as_slice() else { return Ok(vec![]) };
        let ids: Vec<_> = assignments.iter().map(|a| a.id).collect();
        let visible = db::unmuted_quiz_ids(pool, &ids, user.id).await?;
        assignments.retain(|a| visible.contains(&a.id));
    }
    if assignments.is_empty() {
        return Ok(vec![]);
    }
    service_rows(pool, &setup.course, &setup.all_users, &setup.outcomes, &assignments,
        setup.scale_opts.as_ref(), call.ctx.clock.now_naive(), call.ctx.app.test_mode).await
}

#[allow(clippy::too_many_arguments)]
async fn service_rows(
    pool: &canvas_db::PgPool,
    context: &CourseRow,
    students: &[StudentRow],
    outcomes: &[LearningOutcomeRow],
    assignments: &[db::QuizLtiAssignment],
    scale: Option<&MasteryScaleOpts>,
    now: NaiveDateTime,
    test_mode: bool,
) -> Result<Vec<LearningOutcomeResultRow>, Fallback> {
    use super::outcomes_service as os;
    let course = context.id;
    let Some(provision) = os::Provision::for_account(pool, context.root_account_id).await? else {
        return Ok(vec![]);
    };
    let client = os::Client {
        provision: &provision,
        context_id: course,
        now,
        test_mode,
    };
    let aids = assignments.iter().map(|a| a.id.to_string()).collect::<Vec<_>>().join(",");
    let oids = outcomes.iter().map(|o| o.id.to_string()).collect::<Vec<_>>().join(",");
    let uuids = students.iter().filter_map(|u| u.uuid.as_deref()).collect::<Vec<_>>().join(",");
    let Some(results) = os::lmgb_results(&client, &aids, &oids, &uuids).await? else {
        return Ok(vec![]);
    };
    if results.is_empty() {
        return Ok(vec![]);
    }
    let duplicates: HashSet<_> = db::rubric_result_keys(pool, course).await?.into_iter().collect();
    let users: HashMap<_, _> = students.iter().filter_map(|u| Some((u.uuid.as_deref()?, u))).collect();
    let outcomes: HashMap<_, _> = outcomes.iter().map(|o| (o.id, o)).collect();
    let assignments: HashMap<_, _> = assignments.iter().map(|a| (a.id, a)).collect();

    // OutcomesServiceAuthoritativeResultsHelper computes percent and mastery
    // from the current scale, ignoring the service's mastery flag.
    let id = |v: &Value| v.as_i64().unwrap_or_else(|| api::paginate::ruby_to_i(v.as_str().unwrap_or_default()));
    let number = |v: &Value| v.as_f64().unwrap_or_else(|| api::format::ruby_to_f(v.as_str().unwrap_or_default()));
    let percent = |score: f64, possible: f64| {
        if possible > 0.0 { (score / possible * 10000.0).round() / 10000.0 } else { 0.0 }
    };
    let mut rows = Vec::new();
    for result in results {
        let aid = id(&result["associated_asset_id"]);
        let oid = id(&result["external_outcome_id"]);
        let Some(uuid) = result["user_uuid"].as_str() else { continue };
        let (Some(user), Some(outcome), Some(assignment)) = (users.get(uuid), outcomes.get(&oid), assignments.get(&aid)) else {
            continue;
        };
        if duplicates.contains(&(uuid.to_owned(), oid, aid)) {
            continue;
        }
        let (points, mastery) = if let Some(prof) = scale.and_then(|s| s.proficiency.as_ref()) {
            (prof.points_possible(), prof.mastery_points())
        } else {
            let criterion = OutcomeCriterion::from_yaml(outcome.data.as_deref())?;
            (criterion.points_possible, criterion.mastery_points)
        };
        let possible = number(&result["points_possible"]);
        let score = result.get("points").filter(|p| !p.is_null()).map(number);
        let fraction = percent(score.unwrap_or_default(), possible);
        let stamp = result["submitted_at"].as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.naive_utc());
        rows.push(LearningOutcomeResultRow {
            context_type: Some("Course".into()),
            context_id: Some(course),
            learning_outcome_id: Some(oid),
            user_id: Some(user.id),
            title: Some(format!("{}, {}", user.name.as_deref().unwrap_or_default(), assignment.title.as_deref().unwrap_or_default())),
            submitted_at: stamp,
            assessed_at: stamp,
            associated_asset_type: Some("Assignment".into()),
            associated_asset_id: Some(aid),
            possible: Some(possible),
            score,
            percent: Some(fraction),
            mastery: Some(fraction >= percent(mastery.unwrap_or_default(), points.unwrap_or_default())),
            hide_points: Some(false),
            hidden: Some(false),
            ..Default::default()
        });
    }
    Ok(rows)
}

fn result_time_secs(r: &LearningOutcomeResultRow) -> i64 {
    r.submitted_at
        .or(r.assessed_at)
        .map(|dt| dt.and_utc().timestamp())
        .unwrap_or(0)
}

fn compute_rollup_score(
    outcome: &LearningOutcomeRow,
    results: &[&LearningOutcomeResultRow],
    scale_opts: Option<&MasteryScaleOpts>,
    new_decaying_ff: bool,
) -> Result<ComputedRollupScore, Fallback> {
    let crit = OutcomeCriterion::from_yaml(outcome.data.as_deref())?;
    let (points_possible, mastery_points) = match scale_opts.and_then(|s| s.proficiency.as_ref()) {
        Some(prof) => (prof.points_possible(), prof.mastery_points()),
        None => (crit.points_possible, crit.mastery_points),
    };
    let raw_method = match scale_opts.and_then(|s| s.calculation_method.as_deref()) {
        Some(m) if !m.is_empty() => m,
        _ => outcome.calculation_method.as_deref().unwrap_or("highest"),
    };
    let calc_int = match scale_opts.and_then(|s| s.calculation_method.as_deref()) {
        Some(m) if !m.is_empty() => scale_opts.and_then(|s| s.calculation_int),
        _ => outcome.calculation_int,
    };

    let adjusted_method = if new_decaying_ff {
        match raw_method {
            "standard_decaying_average" => "decaying_average",
            "decaying_average" | "weighted_average" => "weighted_average",
            other => other,
        }
    } else {
        match raw_method {
            "standard_decaying_average" | "decaying_average" | "weighted_average" => {
                "weighted_average"
            }
            other => other,
        }
    };

    let result_score = |r: &LearningOutcomeResultRow| -> Option<f64> {
        if let Some(pct) = r.percent {
            let base = if points_possible.is_some_and(|p| p > 0.0) {
                points_possible?
            } else {
                mastery_points?
            };
            Some(pct * base)
        } else {
            r.score
        }
    };

    let scaled_score = |r: &LearningOutcomeResultRow| -> Option<f64> {
        let is_quiz = r.artifact_type.as_deref() == Some("Quizzes::QuizSubmission");
        if is_quiz
            && matches!(
                raw_method,
                "decaying_average"
                    | "latest"
                    | "average"
                    | "standard_decaying_average"
                    | "weighted_average"
            )
        {
            let mut total = 0.0;
            let mut weighted = 0.0;
            for lor in results {
                if lor.association_id == r.association_id
                    && lor.learning_outcome_id == r.learning_outcome_id
                    && lor.association_type == r.association_type
                {
                    if let (Some(poss), Some(pct)) = (lor.possible, lor.percent) {
                        total += poss;
                        weighted += poss * pct;
                    }
                }
            }
            if total == 0.0 {
                return None;
            }
            let poss = if points_possible.is_some_and(|p| p > 0.0) {
                points_possible?
            } else {
                mastery_points?
            };
            Some((weighted / total) * poss)
        } else {
            result_score(r)
        }
    };

    let mut sorted = results.to_vec();
    sorted.sort_by_key(|r| result_time_secs(r));

    let score_sets: Vec<(Option<f64>, &LearningOutcomeResultRow)> = match raw_method {
        "decaying_average" | "standard_decaying_average" | "weighted_average" => {
            sorted.iter().map(|&r| (scaled_score(r), r)).collect()
        }
        "n_mastery" | "highest" | "average" => {
            results.iter().map(|&r| (scaled_score(r), r)).collect()
        }
        "latest" => match sorted.last() {
            Some(&last) => vec![(scaled_score(last), last)],
            None => vec![],
        },
        _ => results.iter().map(|&r| (scaled_score(r), r)).collect(),
    };

    let calculated: Option<(f64, Vec<&LearningOutcomeResultRow>)> = match adjusted_method {
        "decaying_average" => {
            // standard_decaying_average
            let decay_rate = calc_int.unwrap_or(65) as f64;
            let rem = 100.0 - decay_rate;
            let scores: Vec<f64> = score_sets.iter().filter_map(|(s, _)| *s).collect();
            let used: Vec<&LearningOutcomeResultRow> = score_sets.iter().map(|(_, r)| *r).collect();
            if scores.is_empty() {
                None
            } else if scores.len() == 1 {
                Some((round2(scores[0]), used))
            } else {
                let mut acc = scores[0];
                for &s in &scores[1..] {
                    acc = (acc * (0.01 * rem)) + (s * (0.01 * decay_rate));
                }
                Some((round2(acc), used))
            }
        }
        "weighted_average" => {
            // decaying_average_set (legacy)
            let weight = calc_int.unwrap_or(65) as f64;
            let mut sets = score_sets;
            if let Some((latest_s, latest_r)) = sets.pop() {
                if let Some(ls) = latest_s {
                    if sets.is_empty() {
                        Some((round2(ls), vec![latest_r]))
                    } else {
                        let older_scores: Vec<f64> = sets.iter().filter_map(|(s, _)| *s).collect();
                        let older_avg = older_scores.iter().sum::<f64>() / older_scores.len() as f64;
                        let score = round2(ls * (0.01 * weight) + older_avg * (0.01 * (100.0 - weight)));
                        let mut used: Vec<&LearningOutcomeResultRow> =
                            sets.iter().map(|(_, r)| *r).collect();
                        used.push(latest_r);
                        Some((score, used))
                    }
                } else {
                    None
                }
            } else {
                None
            }
        }
        "n_mastery" => {
            let n = calc_int.unwrap_or(5) as usize;
            let mp = mastery_points.unwrap_or(0.0);
            if results.len() < n {
                None
            } else {
                let qualifying: Vec<(f64, &LearningOutcomeResultRow)> = score_sets
                    .into_iter()
                    .filter_map(|(s, r)| s.filter(|&v| v >= mp).map(|v| (v, r)))
                    .collect();
                if qualifying.len() < n {
                    None
                } else {
                    let sum: f64 = qualifying.iter().map(|(v, _)| *v).sum();
                    let avg = round2(sum / qualifying.len() as f64);
                    let used = qualifying.into_iter().map(|(_, r)| r).collect();
                    Some((avg, used))
                }
            }
        }
        "latest" => score_sets.first().and_then(|(s, r)| s.map(|v| (round2(v), vec![*r]))),
        "highest" => score_sets
            .iter()
            .filter_map(|(s, r)| s.map(|v| (v, *r)))
            .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(v, r)| (round2(v), vec![r])),
        "average" => {
            let scores: Vec<f64> = score_sets.iter().filter_map(|(s, _)| *s).collect();
            if scores.is_empty() {
                None
            } else {
                let avg = round2(scores.iter().sum::<f64>() / scores.len() as f64);
                let used: Vec<&LearningOutcomeResultRow> = score_sets.iter().map(|(_, r)| *r).collect();
                Some((avg, used))
            }
        }
        _ => None,
    };

    let (score, hide_points) = match calculated {
        Some((s, used)) => (
            Some(s),
            used.iter().all(|r| r.hide_points.unwrap_or(false)),
        ),
        None => (None, false),
    };

    // latest_result
    let latest = results
        .iter()
        .max_by_key(|r| result_time_secs(r))
        .copied();
    let submitted_at = latest.and_then(|r| r.submitted_at.or(r.assessed_at));
    let title = if submitted_at.is_some() {
        latest
            .and_then(|r| r.title.as_deref())
            .and_then(|t| t.split(", ").nth(1))
            .map(str::to_string)
    } else {
        None
    };

    Ok(ComputedRollupScore {
        outcome_id: outcome.id,
        score,
        count: results.len(),
        hide_points,
        title,
        submitted_at,
    })
}

async fn filter_enrollment_status(
    call: &Call,
    setup: &mut Setup,
) -> Result<(), Fallback> {
    let excludes = call.params.array("exclude");
    let excl_concluded = excludes.iter().any(|e| e == "concluded_enrollments");
    let excl_inactive = excludes.iter().any(|e| e == "inactive_enrollments");
    if !excl_concluded && !excl_inactive {
        return Ok(());
    }
    let mut filters = vec!["deleted".to_string()];
    if excl_concluded {
        filters.push("completed".to_string());
    }
    if excl_inactive {
        filters.push("inactive".to_string());
    }
    let pool = call.ctx.app.db.default_pool();
    let allowed = db::course_filtered_student_ids(pool, setup.course.id, setup.section_id, &filters).await?;
    setup.users.retain(|u| allowed.contains(&u.id));
    setup.all_users.retain(|u| allowed.contains(&u.id));
    Ok(())
}

async fn compute_user_rollups(
    call: &Call,
    setup: &mut Setup,
    all_users: bool,
) -> Result<(Vec<ComputedRollup>, Vec<LearningOutcomeResultRow>), Fallback> {
    filter_enrollment_status(call, setup).await?;
    let excludes = call.params.array("exclude");
    let excl_missing_users = excludes.iter().any(|e| e == "missing_user_rollups");
    let excl_missing_outcomes = excludes.iter().any(|e| e == "missing_outcome_results");
    let pool = call.ctx.app.db.default_pool();

    let target_users: Vec<StudentRow> = if all_users {
        setup.all_users.clone()
    } else {
        setup.users.clone()
    };
    let user_ids: Vec<i64> = target_users.iter().map(|u| u.id).collect();
    let outcome_ids: Vec<i64> = setup.outcomes.iter().map(|o| o.id).collect();

    let includes_alignments = call.params.array("include").iter().any(|i| i == "alignments");
    let results = if !setup.rollup_read_ff || includes_alignments {
        let mut rows = service_results(call, setup, &user_ids).await?;
        rows.extend(db::find_outcome_results_for_course(
            pool,
            setup.course.id,
            &user_ids,
            &outcome_ids,
            false,
            !setup.can_view_all_grades,
            crate::api::locale::collation(crate::api::locale::current()),
        )
        .await?);
        rows
    } else {
        vec![]
    };

    if setup.rollup_read_ff {
        let stored = db::find_stored_outcome_rollups(pool, setup.course.id, &user_ids, &outcome_ids).await?;
        let mut by_user: HashMap<i64, Vec<ComputedRollupScore>> = HashMap::new();
        let mut user_order: Vec<i64> = Vec::new();
        for r in stored {
            if !by_user.contains_key(&r.user_id) {
                user_order.push(r.user_id);
            }
            by_user.entry(r.user_id).or_default().push(ComputedRollupScore {
                outcome_id: r.outcome_id,
                score: r.aggregate_score,
                count: r.results_count.unwrap_or(0) as usize,
                hide_points: r.hide_points.unwrap_or(false),
                title: r.title,
                submitted_at: r.submitted_at,
            });
        }
        let mut rollups: Vec<ComputedRollup> = user_order
            .into_iter()
            .map(|uid| ComputedRollup {
                user_id: uid,
                scores: by_user.remove(&uid).unwrap_or_default(),
            })
            .collect();

        if !excl_missing_users {
            let have: HashSet<i64> = rollups.iter().map(|r| r.user_id).collect();
            for u in &target_users {
                if !have.contains(&u.id) {
                    rollups.push(ComputedRollup {
                        user_id: u.id,
                        scores: vec![],
                    });
                }
            }
        }
        if excl_missing_outcomes {
            let have_oids: HashSet<i64> = rollups
                .iter()
                .flat_map(|r| r.scores.iter().map(|s| s.outcome_id))
                .collect();
            setup
                .outcome_links
                .retain(|l| l.content_id.is_some_and(|id| have_oids.contains(&id)));
            setup.outcomes.retain(|o| have_oids.contains(&o.id));
        }
        if excl_missing_users {
            let have_uids: HashSet<i64> = rollups.iter().map(|r| r.user_id).collect();
            setup.users.retain(|u| have_uids.contains(&u.id));
        }
        return Ok((rollups, results));
    }

    if excl_missing_users {
        let have: HashSet<i64> = results.iter().filter_map(|r| r.user_id).collect();
        setup.users.retain(|u| have.contains(&u.id));
    }
    if excl_missing_outcomes {
        let have: HashSet<i64> = results.iter().filter_map(|r| r.learning_outcome_id).collect();
        setup
            .outcome_links
            .retain(|l| l.content_id.is_some_and(|id| have.contains(&id)));
        setup.outcomes.retain(|o| have.contains(&o.id));
    }

    // Group results by user_id preserving SQL order, then by outcome_id
    let mut by_user: HashMap<i64, Vec<&LearningOutcomeResultRow>> = HashMap::new();
    let mut user_order: Vec<i64> = Vec::new();
    for r in &results {
        let Some(uid) = r.user_id else { continue };
        if !by_user.contains_key(&uid) {
            user_order.push(uid);
        }
        by_user.entry(uid).or_default().push(r);
    }

    let outcome_map: HashMap<i64, &LearningOutcomeRow> =
        setup.outcomes.iter().map(|o| (o.id, o)).collect();

    let mut rollups: Vec<ComputedRollup> = Vec::new();
    for uid in user_order {
        let u_results = by_user.remove(&uid).unwrap_or_default();
        let mut by_outcome: HashMap<i64, Vec<&LearningOutcomeResultRow>> = HashMap::new();
        let mut o_order: Vec<i64> = Vec::new();
        for r in u_results {
            if r.score.is_none() {
                continue;
            }
            let Some(oid) = r.learning_outcome_id else { continue };
            if !by_outcome.contains_key(&oid) {
                o_order.push(oid);
            }
            by_outcome.entry(oid).or_default().push(r);
        }
        let mut scores = Vec::new();
        for oid in o_order {
            if let Some(&outcome) = outcome_map.get(&oid) {
                let ores = by_outcome.remove(&oid).unwrap_or_default();
                scores.push(compute_rollup_score(
                    outcome,
                    &ores,
                    setup.scale_opts.as_ref(),
                    setup.new_decaying_ff,
                )?);
            }
        }
        rollups.push(ComputedRollup {
            user_id: uid,
            scores,
        });
    }

    if !excl_missing_users {
        let have: HashSet<i64> = rollups.iter().map(|r| r.user_id).collect();
        let list = if all_users { &setup.all_users } else { &setup.users };
        for u in list {
            if !have.contains(&u.id) {
                rollups.push(ComputedRollup {
                    user_id: u.id,
                    scores: vec![],
                });
            }
        }
    }

    Ok((rollups, results))
}

fn serialize_rollup_score(s: &ComputedRollupScore) -> Value {
    json!({
        "score": s.score.map(json_number_f64).unwrap_or(Value::Null),
        "title": s.title,
        "submitted_at": opt_time(s.submitted_at),
        "count": s.count,
        "hide_points": s.hide_points,
        "links": {
            "outcome": s.outcome_id.to_string()
        }
    })
}

async fn serialize_user_rollups_with_sections(
    pool: &canvas_db::PgPool,
    course_id: i64,
    section_id: Option<i64>,
    rollups: &[ComputedRollup],
) -> Result<Vec<Value>, Fallback> {
    let uids: Vec<i64> = rollups.iter().map(|r| r.user_id).collect();
    let enrollments = db::course_student_enrollments(pool, course_id, &uids, section_id).await?;
    let mut by_user: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
    for (uid, sid, state) in enrollments {
        by_user.entry(uid).or_default().push((sid, state));
    }
    let mut out = Vec::new();
    for r in rollups {
        let scores: Vec<Value> = r.scores.iter().map(serialize_rollup_score).collect();
        if let Some(secs) = by_user.get(&r.user_id) {
            if section_id.is_some() {
                if let Some((sid, state)) = secs.first() {
                    out.push(json!({
                        "scores": scores,
                        "links": {
                            "user": r.user_id.to_string(),
                            "section": sid.to_string(),
                            "status": state,
                        }
                    }));
                }
            } else {
                for (sid, state) in secs {
                    out.push(json!({
                        "scores": scores.clone(),
                        "links": {
                            "user": r.user_id.to_string(),
                            "section": sid.to_string(),
                            "status": state,
                        }
                    }));
                }
            }
        }
    }
    Ok(out)
}

// ============================================================================
// Linked sideloading (`linked_include_collections`)
// ============================================================================

async fn build_linked_users_json(
    call: &Call,
    course_id: i64,
    users: &[StudentRow],
) -> Result<Vec<Value>, Fallback> {
    if users.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let uids: Vec<i64> = users.iter().map(|u| u.id).collect();
    let need = Need {
        course: Some(course_id),
        users: uids.clone(),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    let mut perm = Perm::load(
        call,
        rows.policy_scope(viewer, call.ctx.domain_root_account.id),
        &OutcomesRubricsScope::default(),
    )
    .await?;
    let includes = vec!["sis_user_id".to_string(), "avatar_url".to_string()];
    let excludes = vec!["personal_info".to_string()];
    const ALLOWED: &[&str] = &[
        "id",
        "name",
        "display_name",
        "sortable_name",
        "sis_id",
        "integration_id",
        "login_id",
        "avatar_url",
    ];
    let serialized: Vec<Value> = perm
        .ask(|p| {
            let v = View {
                p,
                rows: &rows,
                viewer,
                domain_root: call.ctx.domain_root_account.id,
                origin: &call.origin,
            };
            uids.iter()
                .map(|&uid| {
                    let mut m = v.user_json(&UserArgs {
                        user: uid,
                        includes: &includes,
                        course: Some(course_id),
                        enrollments: None,
                        excludes: &excludes,
                    })?;
                    if let Some(id_v) = m.get("id").and_then(|v| v.as_i64()) {
                        m.insert("id".into(), Value::String(id_v.to_string()));
                    }
                    if let Some(sn) = m.get("short_name").cloned() {
                        if !sn.is_null() {
                            m.insert("display_name".into(), sn);
                        }
                    }
                    if let Some(sis) = m.get("sis_user_id").cloned() {
                        if !sis.is_null() {
                            m.insert("sis_id".into(), sis);
                        }
                    }
                    m.retain(|k, _| ALLOWED.contains(&k.as_str()));
                    Ok(Value::Object(m))
                })
                .collect::<Result<Vec<_>, ProjectionError>>()
        })
        .await?
        .map_err(Fallback::from)?;
    Ok(serialized)
}

async fn build_linked_collections(
    call: &Call,
    setup: &mut Setup,
    paginated_users: &[StudentRow],
    results: &[LearningOutcomeResultRow],
) -> Result<Value, Fallback> {
    let mut includes: Vec<String> = Vec::new();
    for inc in call.params.array("include") {
        if !includes.contains(&inc) {
            includes.push(inc);
        }
    }
    let pool = call.ctx.app.db.default_pool();
    let mut linked = Map::new();

    for inc in includes {
        match inc.as_str() {
            "courses" => {
                linked.insert(
                    "courses".into(),
                    json!([{
                        "id": setup.course.id.to_string(),
                        "name": setup.course.name,
                    }]),
                );
            }
            "users" => {
                let ujson = build_linked_users_json(call, setup.course.id, paginated_users).await?;
                linked.insert("users".into(), Value::Array(ujson));
            }
            "outcome_groups" => {
                let mut perm = Perm::load(
                    call,
                    scope_for_context(&setup.ctx, setup.me),
                    &OutcomesRubricsScope::default(),
                )
                .await?;
                let can_edit = perm
                    .context_grants(&setup.ctx, setup.me, "manage_outcomes")
                    .await?;
                let gmap: HashMap<i64, &LearningOutcomeGroupRow> =
                    setup.outcome_groups.iter().map(|g| (g.id, g)).collect();
                let out: Vec<Value> = setup
                    .outcome_groups
                    .iter()
                    .map(|g| {
                        let parent = g.learning_outcome_group_id.and_then(|pid| gmap.get(&pid).copied());
                        outcome_group_json(g, parent, can_edit, false)
                    })
                    .collect();
                linked.insert("outcome_groups".into(), Value::Array(out));
            }
            "outcome_paths" => {
                let gmap: HashMap<i64, &LearningOutcomeGroupRow> =
                    setup.outcome_groups.iter().map(|g| (g.id, g)).collect();
                let omap: HashMap<i64, &LearningOutcomeRow> =
                    setup.outcomes.iter().map(|o| (o.id, o)).collect();
                let mut paths = Vec::new();
                for link in &setup.outcome_links {
                    let Some(oid) = link.content_id else { continue };
                    let Some(outcome) = omap.get(&oid) else { continue };
                    let mut parts: Vec<Value> = Vec::new();
                    if let Some(gid) = link.associated_asset_id {
                        let mut chain = Vec::new();
                        let mut cur = gmap.get(&gid).copied();
                        let mut seen = HashSet::new();
                        while let Some(g) = cur {
                            if g.learning_outcome_group_id.is_none() || !seen.insert(g.id) {
                                break;
                            }
                            chain.push(g.title.clone());
                            cur = g.learning_outcome_group_id.and_then(|pid| gmap.get(&pid).copied());
                        }
                        chain.reverse();
                        for name in chain {
                            parts.push(json!({ "name": name }));
                        }
                    }
                    parts.push(json!({ "name": outcome.short_description }));
                    paths.push(json!({ "id": outcome.id, "parts": parts }));
                }
                linked.insert("outcome_paths".into(), Value::Array(paths));
            }
            "outcomes" => {
                let percents_map: HashMap<i64, Vec<i64>> =
                    if call.params.get("rating_percents") == Some("true") {
                        let (all_rollups, _) = compute_user_rollups(call, setup, true).await?;
                        compute_rating_percents(&all_rollups, &setup.outcomes, setup.scale_opts.as_ref())?
                    } else {
                        HashMap::new()
                    };

                let oids: Vec<i64> = setup.outcomes.iter().map(|o| o.id).collect();
                let mut gs = scope_for_context(&setup.ctx, setup.me);
                for o in &setup.outcomes {
                    match (o.context_type.as_deref(), o.context_id) {
                        (Some("Account"), Some(aid)) => gs.accounts.push(AccountId(aid)),
                        (Some("Course"), Some(cid)) => gs.courses.push(CourseId(cid)),
                        _ => {}
                    }
                }
                let mut perm = Perm::load(call, gs, &OutcomesRubricsScope::default()).await?;
                let updateable = db::updateable_rubrics_outcome_ids(pool, &oids).await?;
                let assessed = db::assessed_outcome_ids(pool, &oids, None).await?;
                let mut friendly_descriptions = HashMap::new();
                if perm
                    .account_feature_enabled(
                        setup.course.root_account_id,
                        "improved_outcomes_management",
                    )
                    .await?
                    && perm
                        .site_admin_feature_enabled("outcomes_friendly_description")
                        .await?
                {
                    let chain = db::account_chain_ids(pool, setup.course.account_id).await?;
                    friendly_descriptions = db::friendly_descriptions_for_outcomes(
                        pool,
                        &chain,
                        Some(setup.course.id),
                        &oids,
                    )
                    .await?;
                }

                // Build alignment_asset_string_map per outcome (published assignments only)
                let align_map = outcome_assignment_asset_strings(call, pool, &perm, setup.course.id, setup.course.root_account_id, &oids).await?;
                let mut o_to_g: HashMap<i64, i64> = HashMap::new();
                for l in &setup.outcome_links {
                    if let (Some(oid), Some(gid)) = (l.content_id, l.associated_asset_id) {
                        o_to_g.insert(oid, gid);
                    }
                }
                let add_defaults = call.params.get("add_defaults") == Some("true");
                let mut out = Vec::with_capacity(setup.outcomes.len());
                for o in &setup.outcomes {
                    let can_edit = can_edit_outcome(&mut perm, o, setup.me).await?;
                    let opts = OutcomeJsonOpts {
                        abbrev: false,
                        add_defaults,
                        mastery_scales_enabled: setup.mastery_scales_enabled,
                        scale_opts: setup.scale_opts.as_ref(),
                        assessed_outcomes: Some(&assessed),
                        updateable_rubrics: &updateable,
                        friendly_descriptions: &friendly_descriptions,
                        rating_percents: percents_map.get(&o.id).map(Vec::as_slice),
                    };
                    let mut obj = outcome_json(o, can_edit, assessed.contains(&o.id), &opts)?;
                    let aligns = align_map.get(&o.id).cloned().unwrap_or_default();
                    obj.insert(
                        "alignments".into(),
                        Value::Array(aligns.into_iter().map(Value::String).collect()),
                    );
                    obj.insert(
                        "group_id".into(),
                        o_to_g
                            .get(&o.id)
                            .map(|g| Value::String(g.to_string()))
                            .unwrap_or(Value::Null),
                    );
                    out.push(Value::Object(obj));
                }
                linked.insert("outcomes".into(), Value::Array(out));
            }
            "outcome_links" => {
                let oids: Vec<i64> = setup.outcome_links.iter().filter_map(|l| l.content_id).collect();
                let mut gs = scope_for_context(&setup.ctx, setup.me);
                for o in &setup.outcomes {
                    match (o.context_type.as_deref(), o.context_id) {
                        (Some("Account"), Some(aid)) => gs.accounts.push(AccountId(aid)),
                        (Some("Course"), Some(cid)) => gs.courses.push(CourseId(cid)),
                        _ => {}
                    }
                }
                let mut perm = Perm::load(call, gs, &OutcomesRubricsScope::default()).await?;
                let group_can_edit = perm
                    .context_grants(&setup.ctx, setup.me, "manage_outcomes")
                    .await?;
                let updateable = db::updateable_rubrics_outcome_ids(pool, &oids).await?;
                let assessed =
                    db::assessed_outcome_ids(pool, &oids, Some(("Course", setup.course.id))).await?;
                let omap: HashMap<i64, &LearningOutcomeRow> =
                    setup.outcomes.iter().map(|o| (o.id, o)).collect();
                let gmap: HashMap<i64, &LearningOutcomeGroupRow> =
                    setup.outcome_groups.iter().map(|g| (g.id, g)).collect();
                let empty_fd = HashMap::new();
                let opts = OutcomeJsonOpts {
                    abbrev: true,
                    add_defaults: false,
                    mastery_scales_enabled: setup.mastery_scales_enabled,
                    scale_opts: setup.scale_opts.as_ref(),
                    assessed_outcomes: Some(&assessed),
                    updateable_rubrics: &updateable,
                    friendly_descriptions: &empty_fd,
                    rating_percents: None,
                };
                let mut out = Vec::new();
                for l in &setup.outcome_links {
                    let (Some(oid), Some(gid)) = (l.content_id, l.associated_asset_id) else {
                        continue;
                    };
                    let (Some(outcome), Some(group)) = (omap.get(&oid), gmap.get(&gid)) else {
                        continue;
                    };
                    let o_can_edit = can_edit_outcome(&mut perm, outcome, setup.me).await?;
                    let can_unlink = if group_can_edit {
                        let other = db::outcome_has_other_link(
                            pool,
                            &l.context_type,
                            l.context_id,
                            outcome.id,
                            l.id,
                        )
                        .await?;
                        let can_d = if other {
                            true
                        } else {
                            let native = outcome.context_type.as_deref()
                                == Some(l.context_type.as_str())
                                && outcome.context_id == Some(l.context_id);
                            let filt = if native {
                                None
                            } else {
                                Some((l.context_type.as_str(), l.context_id))
                            };
                            !db::outcome_has_active_alignments(pool, outcome.id, filt).await?
                        };
                        Some(can_d)
                    } else {
                        Some(false)
                    };
                    out.push(outcome_link_json(
                        l,
                        group,
                        None,
                        outcome,
                        group_can_edit,
                        o_can_edit,
                        can_unlink,
                        assessed.contains(&outcome.id),
                        assessed.contains(&outcome.id),
                        &opts,
                        true,
                    )?);
                }
                linked.insert("outcome_links".into(), Value::Array(out));
            }
            "alignments" => {
                let tag_ids: Vec<i64> = results
                    .iter()
                    .filter_map(|r| r.content_tag_id)
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect();
                let tags = db::content_tags_by_ids(pool, &tag_ids).await?;
                let items = serialize_content_tag_alignments(call, pool, &tags).await?;
                linked.insert("alignments".into(), Value::Array(items));
            }
            "outcomes.alignments" => {
                let oids: Vec<i64> = setup.outcomes.iter().map(|o| o.id).collect();
                let tags = db::all_outcome_alignments_tags(pool, &oids).await?;
                let items = serialize_content_tag_alignments(call, pool, &tags).await?;
                linked.insert("outcomes.alignments".into(), Value::Array(items));
            }
            "assignments" => {
                let items = serialize_result_assignments(call, pool, results).await?;
                linked.insert("assignments".into(), Value::Array(items));
            }
            _ => {}
        }
    }

    Ok(Value::Object(linked))
}

/// `find_all_outcome_alignments` per outcome, kept to published assignments,
/// as asset strings. `.uniq` keys on the alignment type, so one assignment
/// both directly and externally aligned is listed twice.
async fn outcome_assignment_asset_strings(
    call: &Call,
    pool: &canvas_db::PgPool,
    perm: &Perm<'_>,
    course_id: i64,
    root_account_id: i64,
    outcome_ids: &[i64],
) -> Result<HashMap<i64, Vec<String>>, Fallback> {
    let external = if perm
        .account_feature_enabled(root_account_id, "outcome_alignment_summary_with_new_quizzes")
        .await?
    {
        let now = call.ctx.clock.now_naive();
        super::outcomes_service::active_os_alignments(pool, course_id, root_account_id, now, call.ctx.app.test_mode).await?
    } else {
        Vec::new()
    };
    let tags = db::direct_outcome_alignments(pool, course_id, outcome_ids).await?;
    let mut aids: Vec<i64> = tags
        .iter()
        .filter(|t| t.content_type.as_deref() == Some("Assignment"))
        .filter_map(|t| t.content_id)
        .collect();
    for &oid in outcome_ids {
        aids.extend(super::outcomes_service::external_quiz_ids(&external, oid));
    }
    aids.sort_unstable();
    aids.dedup();
    let assigns = db::assignments_by_ids(pool, &aids).await?;
    let assign_map: HashMap<i64, AssignmentBriefRow> =
        assigns.into_iter().map(|a| (a.id, a)).collect();

    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    for &oid in outcome_ids {
        let mut list: Vec<String> = Vec::new();
        let mut seen: HashSet<i64> = HashSet::new();
        let mut bank_ids: Vec<i64> = Vec::new();
        for t in tags.iter().filter(|t| t.learning_outcome_id == Some(oid)) {
            if t.content_type.as_deref() == Some("Assignment") {
                if let Some(aid) = t.content_id {
                    if let Some(a) = assign_map.get(&aid) {
                        if a.workflow_state != "unpublished" && seen.insert(a.id) {
                            list.push(format!("assignment_{}", a.id));
                        }
                    }
                }
            } else if t.content_type.as_deref() == Some("AssessmentQuestionBank") {
                if let Some(bid) = t.content_id {
                    bank_ids.push(bid);
                }
            }
        }
        if !bank_ids.is_empty() {
            let mut seen: HashSet<i64> = HashSet::new();
            let indirect = db::indirect_quiz_assignments_for_banks(pool, course_id, &bank_ids).await?;
            for a in indirect {
                if a.workflow_state != "unpublished" && seen.insert(a.id) {
                    list.push(format!("assignment_{}", a.id));
                }
            }
        }
        // `Assignment.active.where(context:, id: ids)`
        let mut quiz_ids = super::outcomes_service::external_quiz_ids(&external, oid);
        quiz_ids.sort_unstable();
        for id in quiz_ids {
            if let Some(a) = assign_map.get(&id)
                && a.context_id == course_id
                && a.workflow_state != "deleted"
                && a.workflow_state != "unpublished"
            {
                list.push(format!("assignment_{}", a.id));
            }
        }
        out.insert(oid, list);
    }
    Ok(out)
}

fn rubric_url(call: &Call, r: &db::RubricRow) -> Result<String, Fallback> {
    let Some(cid) = r.context_id else {
        return Ok(format!("{}/rubrics/{}", call.origin, r.id));
    };
    let path = match r.context_type.as_deref() {
        Some("Course") => "courses",
        Some("Account") => "accounts",
        Some("User") => "users",
        Some(other) => return Err(no_alignment_route(other, "rubric")),
        None => return Ok(format!("{}/rubrics/{}", call.origin, r.id)),
    };
    Ok(format!("{}/{path}/{cid}/rubrics/{}", call.origin, r.id))
}

fn no_alignment_route(context: &str, model: &str) -> Fallback {
    Fallback::raised(
        "NoMethodError",
        format!(
            "undefined method '{}_{model}_url' for an instance of OutcomeResultsController",
            context.to_ascii_lowercase(),
        ),
    )
}

async fn serialize_content_tag_alignments(
    call: &Call,
    pool: &canvas_db::PgPool,
    tags: &[ContentTagRow],
) -> Result<Vec<Value>, Fallback> {
    let assets = tags
        .iter()
        .map(|t| {
            t.content_type
                .clone()
                .zip(t.content_id)
                .ok_or_else(|| Fallback::nil_method("asset_string"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    serialize_alignment_assets(call, pool, assets, false).await
}

// Both include paths use outcome_alignment_html_url. Assignments compact
// missing objects and add submission_types. Alignments call asset_string
// even when a dangling tag resolved to nil.
async fn serialize_alignment_assets(
    call: &Call,
    pool: &canvas_db::PgPool,
    mut assets: Vec<(String, i64)>,
    assignments: bool,
) -> Result<Vec<Value>, Fallback> {
    let mut seen = HashSet::new();
    assets.retain(|key| seen.insert(key.clone()));
    let ids = |kind: &str| assets.iter().filter_map(|(ty, id)| (ty == kind).then_some(*id)).collect::<Vec<_>>();
    let mut rows = HashMap::new();
    let mut insert = |kind: &str, id: i64, title: Option<String>, url: String, types: Option<String>| {
        let mut item = json!({ "id": asset_string(kind, id), "name": title, "html_url": url });
        if assignments {
            item["submission_types"] = json!(types.as_deref().unwrap_or("magic_marker"));
        }
        rows.insert((kind.to_owned(), id), item);
    };
    let base = &call.origin;
    for a in db::assignments_by_ids(pool, &ids("Assignment")).await? {
        insert(
            "Assignment",
            a.id,
            a.title,
            format!("{base}/courses/{}/assignments/{}", a.context_id, a.id),
            a.submission_types,
        );
    }
    for q in db::quizzes_by_ids(pool, &ids("Quizzes::Quiz")).await? {
        insert(
            "Quizzes::Quiz",
            q.id,
            q.title,
            format!("{base}/courses/{}/quizzes/{}", q.context_id, q.id),
            None,
        );
    }
    for b in db::question_banks_by_ids(pool, &ids("AssessmentQuestionBank")).await? {
        insert(
            "AssessmentQuestionBank",
            b.id,
            b.title,
            format!("{base}/courses/{}/question_banks/{}", b.context_id, b.id),
            None,
        );
    }
    for l in db::live_assessments_by_ids(pool, &ids("LiveAssessments::Assessment")).await? {
        insert("LiveAssessments::Assessment", l.id, Some(l.title), String::new(), None);
    }
    for r in db::rubrics_by_ids(pool, &ids("Rubric")).await? {
        let url = rubric_url(call, &r)?;
        insert("Rubric", r.id, r.title, url, None);
    }
    for t in canvas_db::discussions_store::topics_by_ids(pool, &ids("DiscussionTopic")).await? {
        let context = if t.context_type == "Group" { "groups" } else { "courses" };
        insert(
            "DiscussionTopic",
            t.id,
            t.title,
            format!("{base}/{context}/{}/discussion_topics/{}", t.context_id, t.id),
            None,
        );
    }
    for p in db::alignment_pages(pool, &ids("WikiPage")).await? {
        let context = if p.context_type == "Group" { "groups" } else { "courses" };
        let slug = p.url.as_deref().unwrap_or_default();
        insert(
            "WikiPage",
            p.id,
            p.title,
            format!("{base}/{context}/{}/pages/{slug}", p.context_id),
            None,
        );
    }
    let mut out = Vec::new();
    for key in assets {
        if let Some(item) = rows.remove(&key) {
            out.push(item);
            continue;
        }
        // The remaining ContentTag::CONTENT_TYPES either have no model,
        // no title, or no polymorphic route in config/routes.rb.
        match key.0.as_str() {
            "Attachment" => return Err(no_alignment_route("course", "attachment")),
            "LearningOutcome" => return Err(no_alignment_route("course", "learning_outcome")),
            "LearningOutcomeGroup" => return Err(no_alignment_route("course", "learning_outcome_group")),
            "ContextExternalTool" | "Lti::MessageHandler" => return Err(Fallback::raised(
                "NoMethodError", format!("undefined method 'title' for an instance of {}", key.0),
            )),
            _ if assignments => continue,
            _ => return Err(Fallback::nil_method("asset_string")),
        }
    }
    Ok(out)
}

async fn serialize_result_assignments(
    call: &Call,
    pool: &canvas_db::PgPool,
    results: &[LearningOutcomeResultRow],
) -> Result<Vec<Value>, Fallback> {
    let mut ra_ids = Vec::new();
    let mut quiz_ids = Vec::new();
    let mut tag_ids = Vec::new();
    for r in results {
        if r.artifact_type.as_deref() == Some("RubricAssessment") {
            if let Some(aid) = r.artifact_id {
                ra_ids.push(aid);
            }
        }
        if r.association_type.as_deref() == Some("Quizzes::Quiz") {
            if let Some(qid) = r.association_id {
                quiz_ids.push(qid);
            }
        }
        if let Some(tid) = r.content_tag_id {
            tag_ids.push(tid);
        }
    }
    let ra_objs = db::rubric_assessment_association_objects(pool, &ra_ids).await?;
    let quizzes: HashMap<i64, _> = db::quizzes_by_ids(pool, &quiz_ids)
        .await?
        .into_iter()
        .map(|q| (q.id, q))
        .collect();
    let tags: HashMap<i64, _> = db::content_tags_by_ids(pool, &tag_ids)
        .await?
        .into_iter()
        .map(|t| (t.id, t))
        .collect();

    let mut order = Vec::new();
    for r in results {
        let resolved: Option<(String, i64)> =
            if r.association_type.as_deref() == Some("Assignment") {
                r.association_id.map(|id| ("Assignment".into(), id))
            } else if r.artifact_type.as_deref() == Some("RubricAssessment") {
                r.artifact_id.and_then(|aid| ra_objs.get(&aid).cloned())
            } else if r.association_type.as_deref() == Some("Quizzes::Quiz") {
                r.association_id
                    .and_then(|qid| quizzes.get(&qid))
                    .and_then(|q| q.assignment_id)
                    .map(|aid| ("Assignment".into(), aid))
            } else {
                None
            };
        if let Some(asset) = resolved.or_else(|| {
            if r.content_tag_id.is_none() {
                return r.associated_asset_type.clone().zip(r.associated_asset_id);
            }
            let t = tags.get(&r.content_tag_id?)?;
            t.content_type.clone().zip(t.content_id)
        }) {
            order.push(asset);
        }
    }
    serialize_alignment_assets(call, pool, order, true).await
}

fn compute_rating_percents(
    rollups: &[ComputedRollup],
    outcomes: &[LearningOutcomeRow],
    scale_opts: Option<&MasteryScaleOpts>,
) -> Result<HashMap<i64, Vec<i64>>, Fallback> {
    let omap: HashMap<i64, &LearningOutcomeRow> = outcomes.iter().map(|o| (o.id, o)).collect();
    let prof_ratings: Option<Vec<OutcomeRating>> = scale_opts
        .and_then(|s| s.proficiency.as_ref())
        .map(|p| p.ratings_as_outcome_ratings());
    let mut counts: HashMap<i64, Vec<i64>> = HashMap::new();
    for r in rollups {
        for s in &r.scores {
            let Some(score) = s.score else { continue };
            let Some(&outcome) = omap.get(&s.outcome_id) else { continue };
            let ratings = match &prof_ratings {
                Some(pr) => pr.clone(),
                None => OutcomeCriterion::from_yaml(outcome.data.as_deref())?.ratings,
            };
            if ratings.is_empty() {
                continue;
            }
            let entry = counts
                .entry(outcome.id)
                .or_insert_with(|| vec![0i64; ratings.len()]);
            if let Some(idx) = ratings.iter().position(|rt| rt.points <= score) {
                entry[idx] += 1;
            }
        }
    }
    for v in counts.values_mut() {
        let total: i64 = v.iter().sum();
        if total > 0 {
            for c in v.iter_mut() {
                *c = ((100.0 * (*c as f64)) / (total as f64)).round() as i64;
            }
        }
    }
    Ok(counts)
}

// ============================================================================
// Actions
// ============================================================================

async fn rollups(call: Call, raw_course_id: String) -> Outcome {
    let setup = match setup_outcome_results(&call, &raw_course_id, None, ResultsAction::Rollups).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    rollups_response(call, setup).await
}

async fn rollups_response(call: Call, mut setup: Setup) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let base_url = format!(
        "{}/api/v1/courses/{}/outcome_rollups",
        call.origin, setup.course.id
    );

    if call.params.get("aggregate") == Some("course") {
        filter_enrollment_status(&call, &mut setup).await?;
        let user_ids: Vec<i64> = setup.users.iter().map(|u| u.id).collect();
        let outcome_ids: Vec<i64> = setup.outcomes.iter().map(|o| o.id).collect();
        let mut results = service_results(&call, &setup, &user_ids).await?;
        results.extend(db::find_outcome_results_for_course(
            pool,
            setup.course.id,
            &user_ids,
            &outcome_ids,
            false,
            !setup.can_view_all_grades,
            crate::api::locale::collation(crate::api::locale::current()),
        )
        .await?);
        // Compute per-user rollups, then aggregate per outcome (mean or median)
        let (user_rollups, _) = compute_user_rollups(&call, &mut setup, false).await?;
        let stat = call.params.get("aggregate_stat").unwrap_or("mean");
        let mut by_outcome: HashMap<i64, Vec<&ComputedRollupScore>> = HashMap::new();
        let mut o_order: Vec<i64> = Vec::new();
        for r in &user_rollups {
            for s in &r.scores {
                if !by_outcome.contains_key(&s.outcome_id) {
                    o_order.push(s.outcome_id);
                }
                by_outcome.entry(s.outcome_id).or_default().push(s);
            }
        }
        let mut agg_scores: Vec<Value> = Vec::new();
        for oid in o_order {
            let list = by_outcome.remove(&oid).unwrap_or_default();
            let present: Vec<f64> = list.iter().filter_map(|s| s.score).collect();
            let agg_score = if present.is_empty() {
                None
            } else if stat == "median" {
                let mut sorted = present.clone();
                sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let len = sorted.len();
                Some((sorted[(len - 1) / 2] + sorted[len / 2]) / 2.0)
            } else {
                Some(round2(present.iter().sum::<f64>() / present.len() as f64))
            };
            let hide_points = list.iter().all(|s| s.hide_points);
            agg_scores.push(json!({
                "score": agg_score.map(json_number_f64).unwrap_or(Value::Null),
                "title": Value::Null,
                "submitted_at": Value::Null,
                "count": list.len(),
                "hide_points": hide_points,
                "links": { "outcome": oid.to_string() }
            }));
        }
        let mut root = Map::new();
        root.insert(
            "rollups".into(),
            json!([{
                "scores": agg_scores,
                "links": { "course": setup.course.id.to_string() }
            }]),
        );
        if call.params.has("include") {
            let paginated_users = setup.users.clone();
            let linked =
                build_linked_collections(&call, &mut setup, &paginated_users, &results).await?;
            root.insert("linked".into(), linked);
        }
        return Ok(call.json(Value::Object(root)));
    }

    // User rollups (default, sort_by=outcome, or sort_by=contributing_score)
    let sort_by = call.params.get("sort_by").map(str::to_string);
    let sort_order_desc = call.params.get("sort_order") == Some("desc");

    let (page, paginated_users, paginated_rollups, results) = if sort_by.as_deref() == Some("contributing_score") {
        let alignment_id_param = call.params.get("sort_alignment_id").unwrap_or("");
        let content_tag_id: i64 = alignment_id_param
            .rsplit('_')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let all_user_ids: Vec<i64> = setup.users.iter().map(|u| u.id).collect();
        let all_outcome_ids: Vec<i64> = setup.outcomes.iter().map(|o| o.id).collect();
        let mut all_results = db::find_outcome_results_for_course(
            pool,
            setup.course.id,
            &all_user_ids,
            &all_outcome_ids,
            false,
            !setup.can_view_all_grades,
            crate::api::locale::collation(crate::api::locale::current()),
        )
        .await?;
        all_results.extend(service_results(&call, &setup, &all_user_ids).await?);
        let mut score_by_user: HashMap<i64, Option<f64>> = HashMap::new();
        for r in &all_results {
            if r.content_tag_id == Some(content_tag_id) {
                if let Some(uid) = r.user_id {
                    score_by_user.insert(uid, r.score);
                }
            }
        }
        let mut sorted_users = setup.users.clone();
        sorted_users.sort_by(|a, b| {
            let sa = score_by_user.get(&a.id).copied().flatten();
            let sb = score_by_user.get(&b.id).copied().flatten();
            let ord = match (sa, sb) {
                (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
                (Some(_), None) => if sort_order_desc { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Less },
                (None, Some(_)) => if sort_order_desc { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater },
                (None, None) => std::cmp::Ordering::Equal,
            };
            ord.then_with(|| {
                let na = a.sortable_name.as_deref().unwrap_or("").to_lowercase();
                let nb = b.sortable_name.as_deref().unwrap_or("").to_lowercase();
                na.cmp(&nb)
            })
        });
        if sort_order_desc {
            sorted_users.reverse();
        }
        let excludes = call.params.array("exclude");
        if excludes.iter().any(|e| *e == "missing_user_rollups") {
            let with_res: HashSet<i64> = all_results.iter().filter_map(|r| r.user_id).collect();
            sorted_users.retain(|u| with_res.contains(&u.id));
        }
        let Some(page) = Page::from_params(&call.params, sorted_users.len()) else {
            return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
        };
        let p_users = page.slice(&sorted_users).to_vec();
        setup.users = p_users.clone();
        let (rollups, res) = compute_user_rollups(&call, &mut setup, true).await?;
        (page, p_users, rollups, res)
    } else {
        let (mut rollups, results) = compute_user_rollups(&call, &mut setup, false).await?;

        let (page, paginated_users, paginated_rollups) = if sort_by.as_deref() == Some("outcome") {
            let sort_oid = api::paginate::ruby_to_i(call.params.get("sort_outcome_id").unwrap_or("0"));
            let umap: HashMap<i64, StudentRow> = setup
                .users
                .iter()
                .map(|u| (u.id, u.clone()))
                .collect();
            rollups.sort_by(|a, b| {
                let sa = a.scores.iter().find(|s| s.outcome_id == sort_oid).and_then(|s| s.score);
                let sb = b.scores.iter().find(|s| s.outcome_id == sort_oid).and_then(|s| s.score);
                let ord = match (sa, sb) {
                    (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
                    (Some(_), None) => if sort_order_desc { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Less },
                    (None, Some(_)) => if sort_order_desc { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater },
                    (None, None) => std::cmp::Ordering::Equal,
                };
                ord.then_with(|| {
                    let na = umap.get(&a.user_id).and_then(|u| u.sortable_name.as_deref()).unwrap_or("").to_lowercase();
                    let nb = umap.get(&b.user_id).and_then(|u| u.sortable_name.as_deref()).unwrap_or("").to_lowercase();
                    na.cmp(&nb)
                })
            });
            if sort_order_desc {
                rollups.reverse();
            }
            let ordered_users: Vec<StudentRow> = rollups
                .iter()
                .filter_map(|r| umap.get(&r.user_id).cloned())
                .collect();
            let Some(page) = Page::from_params(&call.params, ordered_users.len()) else {
                return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
            };
            let p_users = page.slice(&ordered_users).to_vec();
            let p_ids: HashSet<i64> = p_users.iter().map(|u| u.id).collect();
            let p_rollups: Vec<ComputedRollup> = rollups
                .into_iter()
                .filter(|r| p_ids.contains(&r.user_id))
                .collect();
            (page, p_users, p_rollups)
        } else {
            let Some(page) = Page::from_params(&call.params, setup.users.len()) else {
                return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
            };
            let p_users = page.slice(&setup.users).to_vec();
            let p_rollups = if sort_by.as_deref() == Some("student") {
                let mut rmap: HashMap<i64, ComputedRollup> =
                    rollups.into_iter().map(|r| (r.user_id, r)).collect();
                p_users
                    .iter()
                    .filter_map(|u| rmap.remove(&u.id))
                    .collect()
            } else {
                // Note: in Rails `user_rollups_json` without `sort_by=student`, `rollups` is NOT sliced
                // to `@users` unless paginated — wait: `Api.paginate(@users)` paginates `@users`, and
                // `outcome_results_rollups_json(rollups)` returns all `rollups` in Rails?!
                // Let's match Rails: if total_users <= per_page, all rollups match; if paginated without
                // sort_by, Rails still returns `rollups` (only `meta` & `linked.users` use paginated `@users`)!
                rollups
            };
            (page, p_users, p_rollups)
        };
        (page, paginated_users, paginated_rollups, results)
    };

    let link = page.link_header(&base_url, &call.params);
    let meta = jsonapi_meta(&page, &base_url, &call.params);
    let serialized = serialize_user_rollups_with_sections(
        pool,
        setup.course.id,
        setup.section_id,
        &paginated_rollups,
    )
    .await?;

    let mut root = Map::new();
    root.insert("rollups".into(), Value::Array(serialized));
    root.insert("meta".into(), meta);
    if call.params.has("include") {
        let linked =
            build_linked_collections(&call, &mut setup, &paginated_users, &results).await?;
        root.insert("linked".into(), linked);
    }
    Ok(api::with_link(call.json(Value::Object(root)), &link))
}

async fn index_action(call: Call, raw_course_id: String) -> Outcome {
    let mut setup = match setup_outcome_results(&call, &raw_course_id, None, ResultsAction::Results).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let include_hidden = call.params.boolean("include_hidden");
    let pool = call.ctx.app.db.default_pool();
    let user_ids: Vec<i64> = setup.users.iter().map(|u| u.id).collect();
    let outcome_ids: Vec<i64> = setup.outcomes.iter().map(|o| o.id).collect();
    let mut results = service_results(&call, &setup, &user_ids).await?;
    results.extend(db::find_outcome_results_for_course(
        pool,
        setup.course.id,
        &user_ids,
        &outcome_ids,
        include_hidden,
        !setup.can_view_all_grades,
        crate::api::locale::collation(crate::api::locale::current()),
    )
    .await?);

    let Some(page) = Page::from_params(&call.params, results.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let slice = page.slice(&results);
    let base_url = format!(
        "{}/api/v1/courses/{}/outcome_results",
        call.origin, setup.course.id
    );
    let link = page.link_header(&base_url, &call.params);

    // Preload alignment content_tags, rubric_assessments, and quizzes for `links`
    let tag_ids: Vec<i64> = slice.iter().filter_map(|r| r.content_tag_id).collect();
    let tags: HashMap<i64, _> = db::content_tags_by_ids(pool, &tag_ids)
        .await?
        .into_iter()
        .map(|t| (t.id, t))
        .collect();
    let ra_ids: Vec<i64> = slice
        .iter()
        .filter(|r| r.artifact_type.as_deref() == Some("RubricAssessment"))
        .filter_map(|r| r.artifact_id)
        .collect();
    let ra_objs = db::rubric_assessment_association_objects(pool, &ra_ids).await?;
    let quiz_ids: Vec<i64> = slice
        .iter()
        .filter(|r| r.association_type.as_deref() == Some("Quizzes::Quiz"))
        .filter_map(|r| r.association_id)
        .collect();
    let quizzes: HashMap<i64, _> = db::quizzes_by_ids(pool, &quiz_ids)
        .await?
        .into_iter()
        .map(|q| (q.id, q))
        .collect();

    let mut out = Vec::with_capacity(slice.len());
    for r in slice {
        // Persisted results join content_tags. The service builds both
        // the tag and result in memory, so neither has a database id.
        let alignment_str = r
            .content_tag_id
            .and_then(|tid| tags.get(&tid))
            .and_then(|t| Some(asset_string(t.content_type.as_deref()?, t.content_id?)))
            .or_else(|| Some(asset_string(r.associated_asset_type.as_deref()?, r.associated_asset_id?)))
            .unwrap_or_default();
        let assignment_str: Option<String> = if r.association_type.as_deref() == Some("Assignment") {
            r.association_id.map(|id| format!("assignment_{id}"))
        } else if r.artifact_type.as_deref() == Some("RubricAssessment") {
            r.artifact_id
                .and_then(|aid| ra_objs.get(&aid))
                .map(|(t, id)| asset_string(t, *id))
        } else if r.association_type.as_deref() == Some("Quizzes::Quiz") {
            r.association_id
                .and_then(|qid| quizzes.get(&qid))
                .and_then(|q| q.assignment_id)
                .map(|id| format!("assignment_{id}"))
        } else {
            None
        };
        let mut m = Map::new();
        m.insert("id".into(), json!(r.content_tag_id.map(|_| r.id)));
        m.insert(
            "score".into(),
            r.score.map(json_number_f64).unwrap_or(Value::Null),
        );
        m.insert(
            "mastery".into(),
            r.mastery.map(|b| json!(b)).unwrap_or(Value::Null),
        );
        m.insert(
            "possible".into(),
            r.possible.map(json_number_f64).unwrap_or(Value::Null),
        );
        m.insert(
            "percent".into(),
            r.percent.map(json_number_f64).unwrap_or(Value::Null),
        );
        m.insert(
            "hide_points".into(),
            r.hide_points.map(|b| json!(b)).unwrap_or(Value::Null),
        );
        m.insert(
            "hidden".into(),
            r.hidden.map(|b| json!(b)).unwrap_or(Value::Null),
        );
        m.insert(
            "submitted_or_assessed_at".into(),
            opt_time(r.submitted_at.or(r.assessed_at)),
        );
        m.insert(
            "links".into(),
            json!({
                "user": r.user_id.map(|u| u.to_string()).unwrap_or_default(),
                "learning_outcome": r.learning_outcome_id.map(|o| o.to_string()).unwrap_or_default(),
                "alignment": alignment_str,
                "assignment": opt_str(assignment_str),
            }),
        );
        out.push(Value::Object(m));
    }

    let mut root = Map::new();
    root.insert("outcome_results".into(), Value::Array(out));
    if call.params.has("include") {
        let users_clone = setup.users.clone();
        let linked = build_linked_collections(&call, &mut setup, &users_clone, slice).await?;
        root.insert("linked".into(), linked);
    }
    Ok(api::with_link(call.json(Value::Object(root)), &link))
}

fn asset_string(class_name: &str, id: i64) -> String {
    let prefix = match class_name {
        "Assignment" => "assignment",
        "Quizzes::Quiz" => "quizzes:quiz",
        "AssessmentQuestionBank" => "assessment_question_bank",
        "LiveAssessments::Assessment" => "live_assessments/assessment",
        "Rubric" => "rubric",
        "DiscussionTopic" => "discussion_topic",
        "WikiPage" => "wiki_page",
        other => other,
    };
    format!("{prefix}_{id}")
}

fn csv_escape_field(field: &str, sep: char) -> String {
    if field.contains(sep) || field.contains('"') || field.contains('\n') || field.contains('\r') {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn format_csv_row(fields: &[String], sep: char) -> String {
    let mut line = String::new();
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            line.push(sep);
        }
        line.push_str(&csv_escape_field(f, sep));
    }
    line.push('\n');
    line
}

fn format_csv_float(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{:.1}", v)
    } else {
        v.to_string()
    }
}

async fn rollups_csv(call: Call, raw_course_id: String) -> Outcome {
    let setup = match setup_outcome_results(&call, &raw_course_id, None, ResultsAction::Rollups).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    csv_response(call, setup).await
}

async fn csv_response(call: Call, mut setup: Setup) -> Outcome {
    let (rollups, _) = compute_user_rollups(&call, &mut setup, false).await?;
    let pool = call.ctx.app.db.default_pool();

    let gmap: HashMap<i64, &LearningOutcomeGroupRow> =
        setup.outcome_groups.iter().map(|g| (g.id, g)).collect();
    let omap: HashMap<i64, &LearningOutcomeRow> =
        setup.outcomes.iter().map(|o| (o.id, o)).collect();
    let mut path_by_outcome: HashMap<i64, String> = HashMap::new();
    for link in &setup.outcome_links {
        let Some(oid) = link.content_id else { continue };
        if path_by_outcome.contains_key(&oid) {
            continue;
        }
        let Some(outcome) = omap.get(&oid) else { continue };
        let mut parts: Vec<String> = Vec::new();
        if let Some(gid) = link.associated_asset_id {
            let mut chain = Vec::new();
            let mut cur = gmap.get(&gid).copied();
            let mut seen = HashSet::new();
            while let Some(g) = cur {
                if g.learning_outcome_group_id.is_none() || !seen.insert(g.id) {
                    break;
                }
                chain.push(g.title.clone());
                cur = g
                    .learning_outcome_group_id
                    .and_then(|pid| gmap.get(&pid).copied());
            }
            chain.reverse();
            parts.extend(chain);
        }
        parts.push(outcome.short_description.clone());
        path_by_outcome.insert(oid, parts.join(" > "));
    }

    let me_id = call
        .ctx
        .login
        .as_ref()
        .map(|l| l.user.id)
        .ok_or(Fallback::LOGIN_REQUIRED)?;
    let perm = Perm::load(
        &call,
        scope_for_context(&setup.ctx, Some(UserId(me_id))),
        &OutcomesRubricsScope::default(),
    )
    .await?;
    let include_bom = perm
        .user_feature_enabled(me_id, "include_byte_order_mark_in_gradebook_exports")
        .await?;
    let use_semicolon = perm
        .user_feature_enabled(me_id, "use_semi_colon_field_separators_in_gradebook_exports")
        .await?;
    let sep = if use_semicolon { ';' } else { ',' };

    let rollup_user_ids: Vec<i64> = rollups.iter().map(|r| r.user_id).collect();
    let sis_map =
        db::active_sis_user_ids(pool, setup.course.root_account_id, &rollup_user_ids).await?;
    let user_map: HashMap<i64, &StudentRow> =
        setup.users.iter().map(|u| (u.id, u)).collect();

    let prof_mastery_points: Option<f64> = setup
        .scale_opts
        .as_ref()
        .and_then(|s| s.proficiency.as_ref())
        .and_then(|p| p.mastery_points());
    let mut outcome_mastery: HashMap<i64, Option<f64>> = HashMap::new();
    for o in &setup.outcomes {
        let mp = match prof_mastery_points {
            Some(v) => Some(v),
            None => OutcomeCriterion::from_yaml(o.data.as_deref())?.mastery_points,
        };
        outcome_mastery.insert(o.id, mp);
    }

    let mut csv_out = String::new();
    if include_bom {
        csv_out.push('\u{FEFF}');
    }
    let mut header_row = vec![
        "Student name".to_string(),
        "Student ID".to_string(),
        "Student SIS ID".to_string(),
    ];
    for o in &setup.outcomes {
        let path = path_by_outcome
            .get(&o.id)
            .cloned()
            .unwrap_or_else(|| o.short_description.clone());
        header_row.push(format!("{path} result"));
        header_row.push(format!("{path} mastery points"));
    }
    csv_out.push_str(&format_csv_row(&header_row, sep));

    for r in &rollups {
        let uname = user_map
            .get(&r.user_id)
            .and_then(|u| u.name.clone())
            .unwrap_or_default();
        let sis = sis_map
            .get(&r.user_id)
            .cloned()
            .unwrap_or_else(|| "N/A".to_string());
        let mut row = vec![uname, r.user_id.to_string(), sis];
        for o in &setup.outcomes {
            let score = r.scores.iter().find(|s| s.outcome_id == o.id).and_then(|s| s.score);
            row.push(score.map(format_csv_float).unwrap_or_default());
            let mp = outcome_mastery.get(&o.id).copied().flatten();
            row.push(mp.map(format_csv_float).unwrap_or_default());
        }
        csv_out.push_str(&format_csv_row(&row, sep));
    }

    let course_name = setup.course.name.as_deref().unwrap_or("").replace(' ', "_");
    let filename = format!("Outcomes-{course_name}.csv");
    let mut resp = (StatusCode::OK, csv_out).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/csv"),
    );
    if let Ok(cd) = axum::http::HeaderValue::from_str(&format!(
        "attachment; {}",
        crate::file_store::disposition_filename(&filename)
            .replace("%5F", "_")
            .replace("%2D", "-")
    )) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
    }
    Ok(resp)
}

async fn mastery_distribution_action(call: Call, raw_course_id: String) -> Outcome {
    let mut setup = match setup_outcome_results(&call, &raw_course_id, None, ResultsAction::Distribution).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    if !setup.can_view_all_grades {
        return Ok(reject(
            &call,
            StatusCode::FORBIDDEN,
            "insufficient permissions",
        ));
    }
    let includes = call.params.array("include");
    let want_alignment_dists = includes.iter().any(|i| i == "alignment_distributions");

    let (mut rollups, _) = compute_user_rollups(&call, &mut setup, true).await?;
    if call.params.has("student_ids") {
        let sids: HashSet<i64> = call
            .params
            .array("student_ids")
            .iter()
            .map(|s| api::paginate::ruby_to_i(s))
            .collect();
        setup.all_users.retain(|u| sids.contains(&u.id));
        rollups.retain(|r| sids.contains(&r.user_id));
    }

    let prof_ratings: Option<Vec<OutcomeRating>> = setup
        .scale_opts
        .as_ref()
        .and_then(|s| s.proficiency.as_ref())
        .map(|p| p.ratings_as_outcome_ratings());
    let add_defaults = call.params.get("add_defaults") == Some("true");

    let mut distributions: Map<String, Value> = Map::new();
    for outcome in &setup.outcomes {
        let crit = OutcomeCriterion::from_yaml(outcome.data.as_deref())?;
        let mut ratings = match &prof_ratings {
            Some(pr) => pr.clone(),
            None => crit.ratings.clone(),
        };
        if add_defaults {
            apply_rating_defaults(&mut ratings, crit.mastery_points);
        }
        if ratings.is_empty() {
            continue;
        }
        ratings.sort_by(|a, b| {
            b.points
                .partial_cmp(&a.points)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut counts: Vec<(i64, Vec<String>)> = vec![(0, Vec::new()); ratings.len()];
        let mut total_students = 0i64;
        for rollup in &rollups {
            let Some(score) = rollup
                .scores
                .iter()
                .find(|s| s.outcome_id == outcome.id)
                .and_then(|s| s.score)
            else {
                continue;
            };
            total_students += 1;
            if let Some(idx) = ratings.iter().position(|r| r.points <= score) {
                counts[idx].0 += 1;
                counts[idx].1.push(rollup.user_id.to_string());
            }
        }

        // `rating[:points]` keeps its Ruby class: Integer in the default
        // criterion and in YAML that stored one, Float otherwise
        let points_json = |p: f64| -> Value {
            if prof_ratings.is_none() && p.fract() == 0.0 && criterion_points_are_int(outcome.data.as_deref(), p) {
                json!(p as i64)
            } else {
                json_number_f64(p)
            }
        };
        let r_json: Vec<Value> = ratings
            .iter()
            .zip(counts.into_iter())
            .map(|(r, (count, sids))| {
                json!({
                    "description": r.description,
                    "points": points_json(r.points),
                    "color": r.color.as_deref().unwrap_or("#666666"),
                    "count": count,
                    "student_ids": sids,
                })
            })
            .collect();

        distributions.insert(
            outcome.id.to_string(),
            json!({
                "outcome_id": outcome.id.to_string(),
                "ratings": r_json,
                "total_students": total_students,
            }),
        );
    }

    if want_alignment_dists {
        let pool = call.ctx.app.db.default_pool();
        let perm = Perm::load(
            &call,
            scope_for_context(&setup.ctx, setup.me),
            &OutcomesRubricsScope::default(),
        )
        .await?;
        let external = if perm
            .account_feature_enabled(
                setup.course.root_account_id,
                "outcome_alignment_summary_with_new_quizzes",
            )
            .await?
        {
            let now = call.ctx.clock.now_naive();
            let (course_id, root_id) = (setup.course.id, setup.course.root_account_id);
            super::outcomes_service::active_os_alignments(pool, course_id, root_id, now, call.ctx.app.test_mode).await?
        } else {
            Vec::new()
        };

        let only_assign = call.params.boolean("only_assignment_alignments");
        let show_unpublished = call.params.boolean("show_unpublished_assignments");
        let outcome_ids: Vec<i64> = setup.outcomes.iter().map(|o| o.id).collect();
        let direct_tags = db::direct_outcome_alignments(pool, setup.course.id, &outcome_ids).await?;

        let mut assign_ids: Vec<i64> = Vec::new();
        let mut bank_ids_by_outcome: HashMap<i64, Vec<i64>> = HashMap::new();
        for t in &direct_tags {
            match (t.content_type.as_deref(), t.content_id) {
                (Some("Assignment"), Some(cid)) => assign_ids.push(cid),
                (Some("AssessmentQuestionBank"), Some(cid)) => {
                    if let Some(oid) = t.learning_outcome_id {
                        bank_ids_by_outcome.entry(oid).or_default().push(cid);
                    }
                }
                _ => {}
            }
        }
        for o in &setup.outcomes {
            assign_ids.extend(super::outcomes_service::external_quiz_ids(&external, o.id));
        }
        let assigns: HashMap<i64, AssignmentBriefRow> = db::assignments_by_ids(pool, &assign_ids)
            .await?
            .into_iter()
            .map(|a| (a.id, a))
            .collect();

        let all_user_ids: Vec<i64> = setup.all_users.iter().map(|u| u.id).collect();
        let mut all_results = db::find_outcome_results_for_course(
            pool,
            setup.course.id,
            &all_user_ids,
            &outcome_ids,
            false,
            false,
            crate::api::locale::collation(crate::api::locale::current()),
        )
        .await?;
        all_results.extend(service_results(&call, &setup, &all_user_ids).await?);
        let quiz_ids: Vec<i64> = all_results
            .iter()
            .filter(|r| r.associated_asset_type.as_deref() == Some("Quizzes::Quiz"))
            .filter_map(|r| r.associated_asset_id)
            .collect();
        let quizzes: HashMap<i64, _> = db::quizzes_by_ids(pool, &quiz_ids)
            .await?
            .into_iter()
            .map(|q| (q.id, q))
            .collect();

        struct AlignMeta {
            prefixed_id: String,
            tag_id: Option<i64>,
            content_type: &'static str,
            content_id: i64,
        }

        for outcome in &setup.outcomes {
            let mut alignments: Vec<AlignMeta> = Vec::new();
            let mut seen_keys: HashSet<(String, &'static str, i64)> = HashSet::new();
            for t in direct_tags
                .iter()
                .filter(|t| t.learning_outcome_id == Some(outcome.id))
            {
                let (Some(ct), Some(cid)) = (t.content_type.as_deref(), t.content_id) else {
                    continue;
                };
                if only_assign && ct != "Assignment" {
                    continue;
                }
                let ct_static = match ct {
                    "Assignment" => {
                        if !show_unpublished
                            && assigns
                                .get(&cid)
                                .is_some_and(|a| a.workflow_state == "unpublished")
                        {
                            continue;
                        }
                        "Assignment"
                    }
                    "Rubric" => "Rubric",
                    "AssessmentQuestionBank" => "AssessmentQuestionBank",
                    _ => continue,
                };
                let pid = format!("D_{}", t.id);
                if seen_keys.insert((pid.clone(), ct_static, cid)) {
                    alignments.push(AlignMeta {
                        prefixed_id: pid,
                        tag_id: Some(t.id),
                        content_type: ct_static,
                        content_id: cid,
                    });
                }
            }

            if let Some(bids) = bank_ids_by_outcome.get(&outcome.id) {
                let indirect_assigns =
                    db::indirect_quiz_assignments_for_banks(pool, setup.course.id, bids).await?;
                for a in indirect_assigns {
                    if !show_unpublished && a.workflow_state == "unpublished" {
                        continue;
                    }
                    let pid = format!("I_{}", a.id);
                    if seen_keys.insert((pid.clone(), "Assignment", a.id)) {
                        alignments.push(AlignMeta {
                            prefixed_id: pid,
                            tag_id: None,
                            content_type: "Assignment",
                            content_id: a.id,
                        });
                    }
                }
            }

            // `find_external_quiz_alignments`: `Assignment.active.where(context:, id:)`
            let mut quiz_ids = super::outcomes_service::external_quiz_ids(&external, outcome.id);
            quiz_ids.sort_unstable();
            for id in quiz_ids {
                let Some(a) = assigns.get(&id) else { continue };
                if a.context_id != setup.course.id || a.workflow_state == "deleted" {
                    continue;
                }
                if !show_unpublished && a.workflow_state == "unpublished" {
                    continue;
                }
                let pid = format!("E_{id}");
                if seen_keys.insert((pid.clone(), "Assignment", id)) {
                    alignments.push(AlignMeta {
                        prefixed_id: pid,
                        tag_id: None,
                        content_type: "Assignment",
                        content_id: id,
                    });
                }
            }

            if alignments.is_empty() {
                continue;
            }
            let crit = OutcomeCriterion::from_yaml(outcome.data.as_deref())?;
            let mut ratings = match &prof_ratings {
                Some(pr) => pr.clone(),
                None => crit.ratings.clone(),
            };
            if ratings.is_empty() {
                continue;
            }
            ratings.sort_by(|a, b| {
                b.points
                    .partial_cmp(&a.points)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });

            let mut align_dists = Map::new();
            for al in &alignments {
                let mut counts: Vec<(i64, Vec<String>)> = vec![(0, Vec::new()); ratings.len()];
                let mut total_students = 0i64;
                for r in &all_results {
                    if r.learning_outcome_id != Some(outcome.id) {
                        continue;
                    }
                    // matches_alignment_for_result? compares ids directly.
                    // Both tags are unsaved for external alignments.
                    let matched = r.content_tag_id == al.tag_id
                        || (al.content_type == "Assignment"
                            && r.associated_asset_type.as_deref() == Some("Assignment")
                            && r.associated_asset_id == Some(al.content_id))
                        || (al.content_type == "Assignment"
                            && r.associated_asset_type.as_deref() == Some("Quizzes::Quiz")
                            && r.associated_asset_id
                                .and_then(|qid| quizzes.get(&qid))
                                .and_then(|q| q.assignment_id)
                                == Some(al.content_id));
                    if !matched {
                        continue;
                    }
                    let Some(score) = r.score else { continue };
                    total_students += 1;
                    if let Some(idx) = ratings.iter().position(|rt| rt.points <= score) {
                        counts[idx].0 += 1;
                        if let Some(uid) = r.user_id {
                            counts[idx].1.push(uid.to_string());
                        }
                    }
                }
                let r_json: Vec<Value> = ratings
                    .iter()
                    .zip(counts.into_iter())
                    .map(|(rt, (count, sids))| {
                        json!({
                            "description": rt.description,
                            "points": json_number_f64(rt.points),
                            "color": rt.color.as_deref().unwrap_or("#666666"),
                            "count": count,
                            "student_ids": sids,
                        })
                    })
                    .collect();
                align_dists.insert(
                    al.prefixed_id.clone(),
                    json!({
                        "alignment_id": al.prefixed_id,
                        "ratings": r_json,
                        "total_students": total_students,
                    }),
                );
            }

            if !align_dists.is_empty() {
                if let Some(Value::Object(obj)) = distributions.get_mut(&outcome.id.to_string()) {
                    obj.insert("alignment_distributions".into(), Value::Object(align_dists));
                }
            }
        }
    }

    let students = build_linked_users_json(&call, setup.course.id, &setup.all_users).await?;
    Ok(call.json(json!({
        "outcome_distributions": Value::Object(distributions),
        "students": students,
    })))
}

async fn contributing_scores_action(
    call: Call,
    raw_course_id: String,
    raw_outcome_id: String,
) -> Outcome {
    let setup = match setup_outcome_results(&call, &raw_course_id, Some(&raw_outcome_id), ResultsAction::Results)
        .await?
    {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    if !setup.can_view_all_grades {
        return Ok(reject(
            &call,
            StatusCode::FORBIDDEN,
            "insufficient permissions",
        ));
    }
    let Some(outcome) = setup.outcomes.first() else {
        return Ok(reject(&call, StatusCode::BAD_REQUEST, "outcome not found"));
    };

    let pool = call.ctx.app.db.default_pool();
    let only_assign = call.params.boolean("only_assignment_alignments");
    let show_unpublished = call.params.boolean("show_unpublished_assignments");

    let direct_tags = db::direct_outcome_alignments(pool, setup.course.id, &[outcome.id]).await?;
    let perm = Perm::load(&call, scope_for_context(&setup.ctx, setup.me), &OutcomesRubricsScope::default()).await?;
    let external = if perm
        .account_feature_enabled(setup.course.root_account_id, "outcome_alignment_summary_with_new_quizzes")
        .await?
    {
        let now = call.ctx.clock.now_naive();
        let (course_id, root_id) = (setup.course.id, setup.course.root_account_id);
        super::outcomes_service::active_os_alignments(pool, course_id, root_id, now, call.ctx.app.test_mode).await?
    } else {
        Vec::new()
    };
    let mut bank_ids = Vec::new();
    let mut assign_ids = Vec::new();
    for t in &direct_tags {
        match t.content_type.as_deref() {
            Some("Assignment") => {
                if let Some(id) = t.content_id {
                    assign_ids.push(id);
                }
            }
            Some("AssessmentQuestionBank") => {
                if let Some(id) = t.content_id {
                    bank_ids.push(id);
                }
            }
            _ => {}
        }
    }
    let assigns: HashMap<i64, _> = db::assignments_by_ids(pool, &assign_ids)
        .await?
        .into_iter()
        .map(|a| (a.id, a))
        .collect();
    let banks: HashMap<i64, _> = db::question_banks_by_ids(pool, &bank_ids)
        .await?
        .into_iter()
        .map(|b| (b.id, b))
        .collect();
    let indirect_assigns =
        db::indirect_quiz_assignments_for_banks(pool, setup.course.id, &bank_ids).await?;

    let rubric_ids: Vec<_> = direct_tags
        .iter()
        .filter(|t| !only_assign && t.content_type.as_deref() == Some("Rubric"))
        .filter_map(|t| t.content_id)
        .collect();
    let rubrics: HashMap<_, _> = db::rubrics_by_ids(pool, &rubric_ids)
        .await?
        .into_iter()
        .map(|r| (r.id, r))
        .collect();

    struct AlignEntry {
        prefixed_id: String,
        tag_id: Option<i64>,
        content_type: String,
        content_id: i64,
        name: String,
        html_url: String,
    }
    let mut alignments: Vec<AlignEntry> = Vec::new();
    for t in &direct_tags {
        let (Some(ct), Some(cid)) = (t.content_type.as_deref(), t.content_id) else {
            continue;
        };
        if only_assign && ct != "Assignment" {
            continue;
        }
        match ct {
            "Assignment" => {
                let Some(a) = assigns.get(&cid) else { continue };
                if !show_unpublished && a.workflow_state == "unpublished" {
                    continue;
                }
                alignments.push(AlignEntry {
                    prefixed_id: format!("D_{}", t.id),
                    tag_id: Some(t.id),
                    content_type: "Assignment".into(),
                    content_id: a.id,
                    name: a.title.clone().unwrap_or_default(),
                    html_url: format!("{}/courses/{}/assignments/{}", call.origin, a.context_id, a.id),
                });
            }
            "AssessmentQuestionBank" => {
                let Some(b) = banks.get(&cid) else { continue };
                alignments.push(AlignEntry {
                    prefixed_id: format!("D_{}", t.id),
                    tag_id: Some(t.id),
                    content_type: "AssessmentQuestionBank".into(),
                    content_id: b.id,
                    name: b.title.clone().unwrap_or_default(),
                    html_url: format!("{}/courses/{}/question_banks/{}", call.origin, b.context_id, b.id),
                });
            }
            "Rubric" => {
                let Some(r) = rubrics.get(&cid) else { continue };
                alignments.push(AlignEntry {
                    prefixed_id: format!("D_{}", t.id),
                    tag_id: Some(t.id),
                    content_type: "Rubric".into(),
                    content_id: r.id,
                    name: r.title.clone().unwrap_or_default(),
                    html_url: rubric_url(&call, r)?,
                });
            }
            _ => {}
        }
    }
    for a in indirect_assigns {
        if !show_unpublished && a.workflow_state == "unpublished" {
            continue;
        }
        alignments.push(AlignEntry {
            prefixed_id: format!("I_{}", a.id),
            tag_id: None,
            content_type: "Assignment".into(),
            content_id: a.id,
            name: a.title.clone().unwrap_or_default(),
            html_url: format!("{}/courses/{}/assignments/{}", call.origin, a.context_id, a.id),
        });
    }
    // `find_external_quiz_alignments`: `Assignment.active.where(context:, id:)`
    let mut external_assigns = db::assignments_by_ids(pool, &super::outcomes_service::external_quiz_ids(&external, outcome.id)).await?;
    external_assigns.sort_by_key(|a| a.id);
    for a in external_assigns {
        if a.context_id != setup.course.id || a.workflow_state == "deleted" {
            continue;
        }
        if !show_unpublished && a.workflow_state == "unpublished" {
            continue;
        }
        alignments.push(AlignEntry {
            prefixed_id: format!("E_{}", a.id),
            tag_id: None,
            content_type: "Assignment".into(),
            content_id: a.id,
            name: a.title.clone().unwrap_or_default(),
            html_url: format!("{}/courses/{}/assignments/{}", call.origin, a.context_id, a.id),
        });
    }

    let mut by_tag: HashMap<i64, &str> = HashMap::new();
    let mut by_assign: HashMap<i64, &str> = HashMap::new();
    for a in &alignments {
        if let Some(tid) = a.tag_id {
            by_tag.insert(tid, a.prefixed_id.as_str());
        }
        if a.content_type == "Assignment" {
            by_assign.insert(a.content_id, a.prefixed_id.as_str());
        }
    }

    let user_ids: Vec<i64> = setup.users.iter().map(|u| u.id).collect();
    let mut results = db::find_outcome_results_for_course(
        pool,
        setup.course.id,
        &user_ids,
        &[outcome.id],
        false,
        false,
        crate::api::locale::collation(crate::api::locale::current()),
    )
    .await?;
    results.extend(service_results(&call, &setup, &user_ids).await?);
    let quiz_ids: Vec<i64> = results
        .iter()
        .filter(|r| r.associated_asset_type.as_deref() == Some("Quizzes::Quiz"))
        .filter_map(|r| r.associated_asset_id)
        .collect();
    let quizzes: HashMap<i64, _> = db::quizzes_by_ids(pool, &quiz_ids)
        .await?
        .into_iter()
        .map(|q| (q.id, q))
        .collect();

    let mut scores_json = Vec::new();
    for r in &results {
        let matched = if r.associated_asset_type.as_deref() == Some("Assignment") {
            r.associated_asset_id.and_then(|aid| by_assign.get(&aid).copied())
        } else if r.associated_asset_type.as_deref() == Some("Quizzes::Quiz") {
            r.associated_asset_id
                .and_then(|qid| quizzes.get(&qid))
                .and_then(|q| q.assignment_id)
                .and_then(|aid| by_assign.get(&aid).copied())
        } else {
            r.content_tag_id.and_then(|tid| by_tag.get(&tid).copied())
        };
        if let Some(aid) = matched {
            scores_json.push(json!({
                "user_id": r.user_id.map(|u| u.to_string()).unwrap_or_default(),
                "alignment_id": aid,
                "score": r.score.map(json_number_f64).unwrap_or(Value::Null),
                "submitted_or_assessed_at": opt_time(r.submitted_at.or(r.assessed_at)),
            }));
        }
    }

    let alignments_json: Vec<Value> = alignments
        .iter()
        .map(|a| {
            json!({
                "alignment_id": a.prefixed_id,
                "associated_asset_id": a.content_id.to_string(),
                "associated_asset_name": a.name,
                "associated_asset_type": a.content_type,
                "html_url": a.html_url,
            })
        })
        .collect();

    Ok(call.json(json!({
        "outcome": {
            "id": outcome.id.to_string(),
            "title": outcome.short_description,
        },
        "alignments": alignments_json,
        "scores": scores_json,
    })))
}

async fn outcome_order_action(call: Call, raw_course_id: String, body: &[u8]) -> Outcome {
    let setup = match setup_outcome_results(&call, &raw_course_id, None, ResultsAction::Results).await? {
        Ok(s) => s,
        Err(res) => return Ok(res),
    };
    let Some(me) = setup.me else {
        return Ok(unauthorized(&call));
    };
    let parsed: Value = if body.is_empty() {
        return Err(Fallback::raised(
            "JSON::ParserError",
            "An empty string is not a valid JSON string.".into(),
        ));
    } else {
        serde_json::from_slice(body)
            .map_err(|e| Fallback::raised("JSON::ParserError", e.to_string()))?
    };
    let Some(arr) = parsed.as_array() else {
        return Err(match &parsed {
            Value::Object(_) => Fallback::raised(
                "TypeError",
                "no implicit conversion of String into Integer".into(),
            ),
            Value::Null => Fallback::nil_method("each"),
            Value::Bool(true) => {
                Fallback::raised("NoMethodError", "undefined method 'each' for true".into())
            }
            Value::Bool(false) => {
                Fallback::raised("NoMethodError", "undefined method 'each' for false".into())
            }
            Value::Number(n) if n.is_f64() => Fallback::raised(
                "NoMethodError",
                "undefined method 'each' for an instance of Float".into(),
            ),
            Value::Number(_) => Fallback::raised(
                "NoMethodError",
                "undefined method 'each' for an instance of Integer".into(),
            ),
            Value::String(_) => Fallback::raised(
                "NoMethodError",
                "undefined method 'each' for an instance of String".into(),
            ),
            Value::Array(_) => unreachable!(),
        });
    };
    let course_oids: HashSet<i64> = setup.outcomes.iter().map(|o| o.id).collect();
    let mut entries: Vec<(i64, i32)> = Vec::with_capacity(arr.len());
    for item in arr {
        let oid = item.get("outcome_id").and_then(Value::as_i64).unwrap_or(-1);
        if !course_oids.contains(&oid) {
            return Ok(reject(
                &call,
                StatusCode::BAD_REQUEST,
                "Outcomes do not belong to Course",
            ));
        }
        let pos = item.get("position").and_then(Value::as_i64).unwrap_or(0) as i32;
        entries.push((oid, pos));
    }

    let pool = call.ctx.app.db.default_pool();
    writes::set_lmgb_outcome_ordering(
        pool,
        setup.course.root_account_id,
        me.0,
        setup.course.id,
        &entries,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Whether `rubric_criterion[:ratings]` holds `points` as a Ruby Integer:
/// the default criterion (no stored one) does, and stored YAML does where
/// it wrote an integer.
fn criterion_points_are_int(data: Option<&str>, points: f64) -> bool {
    use canvas_core::yaml::Value as Yaml;
    let doc = data.filter(|s| !s.trim().is_empty()).and_then(|s| canvas_core::yaml::decode(s).ok());
    let Some(crit) = doc.as_ref().and_then(|d| d.get("rubric_criterion")) else {
        return true;
    };
    crit.get("ratings").and_then(Yaml::as_array).is_some_and(|rs| {
        rs.iter().any(|r| matches!(r.get("points"), Some(Yaml::Int(n)) if *n as f64 == points))
    })
}
