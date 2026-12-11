//! Read-only API handlers for `submissions_api`:
//! - `for_students` (`GET /api/v1/{courses,sections}/:id/students/submissions`)
//! - `index` (`GET /api/v1/{courses,sections}/:id/assignments/:assignment_id/submissions`)
//! - `show` & `show_anonymous`
//! - `gradeable_students` & `multiple_gradeable_students`
//! - `submission_summary`

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::submissions_rows as sdb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::submission::SubmissionArgs;
use canvas_serializers::submissions_ext::{
    SubmissionExtrasNeed, SubmissionExtrasRows, anonymous_user_display_json,
    assignment_anonymize_students, assignment_post_manually, full_submission_json,
};
use canvas_serializers::{Need, Rows};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::{
    StudentScopeKind, SubPerm, enrollment_state_rank, get_user_considering_section,
    has_str, includes_param, observer_student_ids, parse_local_id,
    resolve_course_or_section, sub_encryption_key, sub_jwt_key, unique_user_ids, value_to_boolean,
    visible_student_enrollments,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::routes::courses::{
    Outcome, accept_language, english, english_context, require_user, ruby_array, unauthorized,
    view,
};

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

pub(super) async fn course_for_students(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        for_students_action(call, Some(course_id), None, lang)
    })
    .await
}

pub(super) async fn section_for_students(
    State(app): State<AppState>,
    Path(section_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        for_students_action(call, None, Some(section_id), lang)
    })
    .await
}

pub(super) async fn course_index(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        index_action(call, Some(course_id), None, assignment_id, lang)
    })
    .await
}

pub(super) async fn section_index(
    State(app): State<AppState>,
    Path((section_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        index_action(call, None, Some(section_id), assignment_id, lang)
    })
    .await
}

pub(super) async fn course_show(
    State(app): State<AppState>,
    Path((course_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        show_action(call, Some(course_id), None, assignment_id, user_id, false, lang)
    })
    .await
}

pub(super) async fn section_show(
    State(app): State<AppState>,
    Path((section_id, assignment_id, user_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        show_action(call, None, Some(section_id), assignment_id, user_id, false, lang)
    })
    .await
}

pub(super) async fn course_show_anonymous(
    State(app): State<AppState>,
    Path((course_id, assignment_id, anonymous_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        show_action(
            call,
            Some(course_id),
            None,
            assignment_id,
            anonymous_id,
            true,
            lang,
        )
    })
    .await
}

pub(super) async fn section_show_anonymous(
    State(app): State<AppState>,
    Path((section_id, assignment_id, anonymous_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        show_action(
            call,
            None,
            Some(section_id),
            assignment_id,
            anonymous_id,
            true,
            lang,
        )
    })
    .await
}

pub(super) async fn gradeable_students(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        gradeable_students_action(call, course_id, assignment_id, lang)
    })
    .await
}

pub(super) async fn multiple_gradeable_students(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        multiple_gradeable_students_action(call, course_id, lang)
    })
    .await
}

pub(super) async fn course_submission_summary(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        submission_summary_action(call, Some(course_id), None, assignment_id, lang)
    })
    .await
}

pub(super) async fn section_submission_summary(
    State(app): State<AppState>,
    Path((section_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        submission_summary_action(call, None, Some(section_id), assignment_id, lang)
    })
    .await
}

// ---------------------------------------------------------------------------
// Helper: ISO8601 parsing matching `Api::ISO8601_REGEX`
// ---------------------------------------------------------------------------

fn parse_api_iso8601(raw: &str) -> Option<NaiveDateTime> {
    // Matches YYYY-MM-DDTHH:MM:SS(.fff)?(Z|[+-]HH:?MM)
    let dt = chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .or_else(|| chrono::DateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%z").ok())
        .or_else(|| chrono::DateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f%z").ok())?;
    Some(dt.naive_utc())
}

// ---------------------------------------------------------------------------
// 1. `submissions_api#for_students`
// ---------------------------------------------------------------------------

async fn for_students_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;

    if call.params.has("grading_period_id") && call.params.get("grading_period_id").is_none() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "grading_period_id is invalid, verify the parameter and type are correct" }),
        )));
    }

    let raw_student_ids = ruby_array(&call.params, "student_ids").unwrap_or_default();
    let is_all = raw_student_ids.iter().any(|s| s == "all");
    let mut requested_student_ids: Vec<i64> = if is_all {
        vec![]
    } else {
        let mut ids = super::map_student_ids(&call, &raw_student_ids).await?;
        if ids.is_empty() {
            ids.push(viewer);
        }
        ids
    };

    // Load base policy for viewer + course
    let base_gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &base_gscope, &CourseworkScope::default(), None).await?;
    let (can_view_all, can_read_grades, can_read_as_admin, can_manage_grades, is_acct_admin, show_sis_info) =
        perm.ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            let manage = p.grants(c, me, "manage_grades");
            let view_all = p.grants(c, me, "view_all_grades");
            let read_g = p.grants(c, me, "read_grades");
            let read_admin = p.grants(c, me, "read_as_admin");
            let acct_admin = p.grants(p.account(c.account), me, "read_as_admin");
            let sis = p.grants(c, me, "read_sis") || p.grants(c, me, "manage_sis");
            (manage || view_all, read_g, read_admin, manage, acct_admin, sis)
        })
        .await?;

    let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
    let mut student_ids: Vec<i64>;
    if is_all && can_view_all {
        let vis = visible_student_enrollments(
            &all_enrolls,
            viewer,
            is_acct_admin,
            ctx.section_id,
            StudentScopeKind::All,
        );
        student_ids = unique_user_ids(&vis);
    } else if can_view_all {
        let vis = visible_student_enrollments(
            &all_enrolls,
            viewer,
            is_acct_admin,
            ctx.section_id,
            StudentScopeKind::All,
        );
        let vis_set: HashSet<i64> = vis.iter().map(|e| e.user_id).collect();
        if requested_student_ids.iter().any(|id| !vis_set.contains(id)) {
            return Ok(unauthorized(&call));
        }
        student_ids = std::mem::take(&mut requested_student_ids);
    } else {
        let mut allowed = observer_student_ids(&all_enrolls, viewer);
        if can_read_grades {
            allowed.push(viewer);
        }
        if allowed.is_empty() {
            return Ok(unauthorized(&call));
        }
        let allowed_set: HashSet<i64> = allowed.iter().copied().collect();
        if is_all {
            student_ids = allowed_set.into_iter().collect();
        } else {
            if requested_student_ids.iter().any(|id| !allowed_set.contains(id)) {
                return Ok(unauthorized(&call));
            }
            student_ids = std::mem::take(&mut requested_student_ids);
        }
    }

    if !is_all && student_ids.len() > 100 {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "too many students" }),
        )));
    }

    // Filter enrollments for `enrollment_state` and `post_to_sis`
    let mut matching_enrolls: Vec<&sdb::CourseEnrollmentRow> = all_enrolls
        .iter()
        .filter(|e| {
            matches!(e.kind.as_str(), "StudentEnrollment" | "StudentViewEnrollment")
                && e.workflow_state != "deleted"
                && ctx.section_id.map_or(true, |sid| e.course_section_id == sid)
        })
        .collect();

    if let Some(es) = call.params.get("enrollment_state").filter(|s| !s.is_empty()) {
        let by_date = call
            .params
            .get("state_based_on_date")
            .map_or(true, |v| value_to_boolean(Some(v)));
        match (es, by_date) {
            ("active", true) => {
                matching_enrolls.retain(|e| e.effective_state.as_deref() == Some("active"));
            }
            ("concluded", true) => {
                matching_enrolls.retain(|e| e.effective_state.as_deref() == Some("completed"));
            }
            ("active", false) => {
                matching_enrolls.retain(|e| e.workflow_state == "active");
            }
            ("concluded", false) => {
                matching_enrolls.retain(|e| e.workflow_state == "completed");
            }
            _ => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "error": "invalid enrollment_state" }),
                )));
            }
        }
        let allowed_set: HashSet<i64> = matching_enrolls.iter().map(|e| e.user_id).collect();
        student_ids.retain(|id| allowed_set.contains(id));
    }

    let post_to_sis = value_to_boolean(call.params.get("post_to_sis"));
    if post_to_sis {
        let sis_set: HashSet<i64> = matching_enrolls
            .iter()
            .filter(|e| e.sis_batch_id.is_some())
            .map(|e| e.user_id)
            .collect();
        student_ids.retain(|id| sis_set.contains(id));
    }

    let mut includes = includes_param(&call.params);
    let raw_asg_ids = ruby_array(&call.params, "assignment_ids").unwrap_or_default();
    let requested_asg_ids: Vec<i64> = raw_asg_ids
        .iter()
        .map(|s| api::paginate::ruby_to_i(s))
        .collect();
    let filter_asg = (!requested_asg_ids.is_empty()).then_some(requested_asg_ids.as_slice());

    let mut assignment_ids =
        sdb::published_course_assignment_ids(pool, ctx.course.id, filter_asg, post_to_sis).await?;
    // `GradingPeriod.active.find(grading_period_id).assignments(@context, assignment_scope)`
    if let Some(gp) = call.params.get("grading_period_id").filter(|g| !g.is_empty()) {
        let gp_id = parse_local_id(gp)?;
        let Some(in_period) = sdb::grading_period_assignment_ids(pool, ctx.course.id, gp_id).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        let in_period: HashSet<i64> = in_period.into_iter().collect();
        assignment_ids.retain(|id| in_period.contains(id));
    }

    if !requested_asg_ids.is_empty() {
        let found: HashSet<i64> = assignment_ids.iter().copied().collect();
        if requested_asg_ids.iter().any(|id| !found.contains(id)) {
            return Ok(call.error(ApiError::Json(
                StatusCode::FORBIDDEN,
                json!({ "error": "invalid assignment ids requested" }),
            )));
        }
    }

    let submitted_since = match call.params.get("submitted_since").filter(|s| !s.is_empty()) {
        Some(raw) => match parse_api_iso8601(raw) {
            Some(dt) => Some(dt),
            None => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": { "submitted_since": "Invalid datetime for submitted_since" } }),
                )));
            }
        },
        None => None,
    };

    let graded_since = match call.params.get("graded_since").filter(|s| !s.is_empty()) {
        Some(raw) => match parse_api_iso8601(raw) {
            Some(dt) => Some(dt),
            None => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": { "graded_since": "Invalid datetime for graded_since" } }),
                )));
            }
        },
        None => None,
    };

    let workflow_state = call.params.get("workflow_state").filter(|s| !s.is_empty());
    let grouped = call
        .params
        .get("grouped")
        .is_some_and(|s| !s.trim().is_empty());
    if grouped {
        includes.push("has_postable_comments".into());
    }

    let exclude_response_fields =
        ruby_array(&call.params, "exclude_response_fields").unwrap_or_default();
    let response_fields = ruby_array(&call.params, "response_fields");

    // Preload assignments to compute assignment visibility for student_ids.
    let now = call.ctx.clock.now_naive();
    let vis_need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: assignment_ids.clone(),
        users: student_ids.clone(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let vis_rows = AssignmentRows::load(pool, &vis_need, domain_root, now).await?;
    let (vis_gscope, vis_cw) = vis_rows.policy_scopes(Some(viewer), domain_root);
    let mut vis_perm = SubPerm::load(&call, &vis_gscope, &vis_cw, None).await?;
    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;
    let vis_map: HashMap<i64, HashSet<i64>> = vis_perm
        .ask(|p| {
            let v = view(&call, p, &vis_rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &vis_rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let mut m: HashMap<i64, HashSet<i64>> = HashMap::new();
            for &aid in &assignment_ids {
                if let Some(a) = vis_rows.assignments.get(&aid) {
                    let mut set = HashSet::new();
                    for &uid in &student_ids {
                        if av.assignment_visible_to_user(a, Some(uid)) {
                            set.insert(uid);
                        }
                    }
                    m.insert(aid, set);
                }
            }
            m
        })
        .await?;

    if !(can_read_as_admin || can_manage_grades) {
        assignment_ids.retain(|aid| {
            vis_map
                .get(aid)
                .is_some_and(|s| student_ids.iter().any(|u| s.contains(u)))
        });
    }

    let base_url = format!("{}{}/students/submissions", call.origin, ctx.context_prefix());

    if grouped {
        // Deduplicate & sort student_ids like `User.where(id: student_ids).order(:id)`
        let ordered_students: Vec<i64> = student_ids
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let Some(page) = Page::from_params(&call.params, ordered_students.len()) else {
            return Ok(call.error(ApiError::NotFound));
        };
        let page_students = page.slice(&ordered_students);
        let link = page.link_header(&base_url, &call.params);

        let subs = sdb::submissions_for_students(
            pool,
            ctx.course.id,
            &assignment_ids,
            page_students,
            workflow_state,
            submitted_since,
            graded_since,
            false,
            false,
        )
        .await?;
        let sub_ids: Vec<i64> = subs.iter().map(|s| s.id).collect();
        let asg_ids_used: Vec<i64> = subs
            .iter()
            .map(|s| s.assignment_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        // Pick best enrollment per student (`state_by_date_rank_sql`)
        let mut best_enroll_by_user: HashMap<i64, &sdb::CourseEnrollmentRow> = HashMap::new();
        for &e in &matching_enrolls {
            if !page_students.contains(&e.user_id) {
                continue;
            }
            best_enroll_by_user
                .entry(e.user_id)
                .and_modify(|cur| {
                    if enrollment_state_rank(e) < enrollment_state_rank(cur) {
                        *cur = e;
                    }
                })
                .or_insert(e);
        }

        let include_total_scores = has_str(&includes, "total_scores");
        let scores_map = if include_total_scores {
            let eids: Vec<i64> = best_enroll_by_user.values().map(|e| e.id).collect();
            sdb::course_scores_for_enrollments(pool, &eids).await?
        } else {
            HashMap::new()
        };

        // Render all page submissions in one batch
        let rendered = render_submissions_batch(
            &call,
            ctx.course.id,
            &sub_ids,
            &asg_ids_used,
            page_students,
            &includes,
            response_fields.as_deref(),
            &exclude_response_fields,
            false,
        )
        .await?;

        let mut subs_by_user: HashMap<i64, Vec<&sdb::FlatSubmissionRef>> = HashMap::new();
        for s in &subs {
            subs_by_user.entry(s.user_id).or_default().push(s);
        }

        // Load pseudonyms if `show_sis_info`
        let sis_rows = if show_sis_info {
            let need = Need {
                course: Some(ctx.course.id),
                users: page_students.to_vec(),
                enrollments: best_enroll_by_user.values().map(|e| e.id).collect(),
                viewer: Some(viewer),
                ..Need::default()
            };
            Some(Rows::load(pool, &need, domain_root).await?)
        } else {
            None
        };

        let mut result = Vec::with_capacity(page_students.len());
        for &uid in page_students {
            let Some(&enr) = best_enroll_by_user.get(&uid) else {
                continue;
            };
            let mut obj = Map::new();
            obj.insert("user_id".into(), uid.into());
            obj.insert("section_id".into(), enr.course_section_id.into());
            let mut student_subs_json = Vec::new();
            if let Some(list) = subs_by_user.get(&uid) {
                for s in list {
                    let visible = can_view_all
                        || vis_map
                            .get(&s.assignment_id)
                            .is_some_and(|set| set.contains(&s.user_id));
                    if visible {
                        if let Some(val) = rendered.get(&s.id) {
                            student_subs_json.push(val.clone());
                        }
                    }
                }
            }
            obj.insert("submissions".into(), Value::Array(student_subs_json));
            if show_sis_info {
                if let Some(ref sr) = sis_rows {
                    let pseudo = enr
                        .sis_pseudonym_id
                        .and_then(|pid| sr.pseudonyms_by_id.get(&pid))
                        .or_else(|| {
                            sr.pseudonyms.get(&uid).and_then(|ps| {
                                ps.iter().find(|p| p.account_id == ctx.course.root_account_id)
                            })
                        })
                        // `SisPseudonym.for` defaults to `require_sis: true`
                        .filter(|p| p.sis_user_id.is_some());
                    if let Some(p) = pseudo {
                        obj.insert("integration_id".into(), p.integration_id.clone().into());
                        obj.insert("sis_user_id".into(), p.sis_user_id.clone().into());
                    }
                }
            }
            if include_total_scores {
                let sc = scores_map.get(&enr.id);
                obj.insert(
                    "computed_final_score".into(),
                    sc.and_then(|x| x.final_score).into(),
                );
                obj.insert(
                    "computed_current_score".into(),
                    sc.and_then(|x| x.current_score).into(),
                );
                if can_view_all {
                    obj.insert(
                        "unposted_final_score".into(),
                        sc.and_then(|x| x.unposted_final_score).into(),
                    );
                    obj.insert(
                        "unposted_current_score".into(),
                        sc.and_then(|x| x.unposted_current_score).into(),
                    );
                }
            }
            result.push(Value::Object(obj));
        }

        return Ok(api::with_link(call.json(Value::Array(result)), &link));
    }

    // --- Flat (non-grouped) `for_students` ---
    let order_by_graded_at = call.params.get("order") == Some("graded_at");
    let descending = call.params.get("order_direction") == Some("descending");
    let use_bookmarked = !descending;

    let raw_bm_page = if use_bookmarked {
        match bm_parse_raw_page(&call.params) {
            Ok(p) => Some(p),
            Err(e) => return Ok(call.error(e)),
        }
    } else {
        None
    };

    let all_subs = sdb::submissions_for_students(
        pool,
        ctx.course.id,
        &assignment_ids,
        &student_ids,
        workflow_state,
        submitted_since,
        graded_since,
        order_by_graded_at,
        descending,
    )
    .await?;

    let per_page = call
        .params
        .get("per_page")
        .map_or(api::paginate::PER_PAGE, api::paginate::ruby_to_i)
        .clamp(1, api::paginate::MAX_PER_PAGE);

    let (page_subs, link): (Vec<&sdb::FlatSubmissionRef>, String) = if use_bookmarked {
        let mut filtered: Vec<&sdb::FlatSubmissionRef> = all_subs.iter().collect();
        let current_page = match raw_bm_page.unwrap_or(BmRawPage::First) {
            BmRawPage::First => "first".to_string(),
            BmRawPage::Decoded(val) => {
                let arr = match val.as_array() {
                    Some(a) if a.len() == 1 => a,
                    _ => return Ok(call.error(bm_invalid_page_error())),
                };
                if order_by_graded_at {
                    match &arr[0] {
                        Value::Null => {
                            filtered.retain(|s| s.graded_at.is_none());
                        }
                        Value::String(ts) => {
                            let Ok(dt) = chrono::DateTime::parse_from_rfc3339(ts.as_str())
                                .map(|d| d.naive_utc())
                                .or_else(|_| chrono::NaiveDateTime::parse_from_str(ts.as_str(), "%Y-%m-%d %H:%M:%S%.f UTC"))
                                .or_else(|_| chrono::NaiveDateTime::parse_from_str(ts.as_str(), "%Y-%m-%d %H:%M:%S UTC"))
                            else {
                                return Ok(call.error(bm_invalid_page_error()));
                            };
                            filtered.retain(|s| match s.graded_at {
                                Some(g) => g >= dt,
                                None => true,
                            });
                        }
                        _ => return Ok(call.error(bm_invalid_page_error())),
                    }
                } else {
                    let Some(min_id) = arr[0].as_i64() else {
                        return Ok(call.error(bm_invalid_page_error()));
                    };
                    filtered.retain(|s| s.id >= min_id);
                }
                call.params
                    .get("page")
                    .map(str::to_string)
                    .unwrap_or_else(|| "first".to_string())
            }
        };
        let limit = per_page as usize;
        let has_next = filtered.len() > limit;
        let next_page = if has_next {
            let next_row = filtered[limit];
            let cursor = if order_by_graded_at {
                match next_row.graded_at {
                    Some(dt) => json!([dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()]),
                    None => json!([Value::Null]),
                }
            } else {
                json!([next_row.id])
            };
            Some(format!("bookmark:{}", bm_json_token_encode(&cursor)))
        } else {
            None
        };
        filtered.truncate(limit);
        let path = base_url.strip_prefix(&call.origin).unwrap_or(&base_url);
        let hdr = bm_link_header(
            &call.origin,
            path,
            &call.params,
            per_page,
            &current_page,
            next_page.as_deref(),
        );
        (filtered, hdr)
    } else {
        let Some(page) = Page::from_params(&call.params, all_subs.len()) else {
            return Ok(call.error(ApiError::NotFound));
        };
        (
            page.slice(&all_subs).iter().collect(),
            page.link_header(&base_url, &call.params),
        )
    };

    let kept_subs: Vec<&sdb::FlatSubmissionRef> = page_subs
        .into_iter()
        .filter(|s| {
            can_view_all
                || vis_map
                    .get(&s.assignment_id)
                    .is_some_and(|set| set.contains(&s.user_id))
        })
        .collect();
    let sub_ids: Vec<i64> = kept_subs.iter().map(|s| s.id).collect();
    let asg_ids_used: Vec<i64> = kept_subs
        .iter()
        .map(|s| s.assignment_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let rendered = render_submissions_batch(
        &call,
        ctx.course.id,
        &sub_ids,
        &asg_ids_used,
        &[],
        &includes,
        response_fields.as_deref(),
        &exclude_response_fields,
        false,
    )
    .await?;

    let out: Vec<Value> = kept_subs
        .iter()
        .filter_map(|s| rendered.get(&s.id).cloned())
        .collect();

    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

// ---------------------------------------------------------------------------
// 2. `submissions_api#index`
// ---------------------------------------------------------------------------

async fn index_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();

    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let (authorized, is_acct_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            let ok = p.grants(c, me, "manage_grades") || p.grants(c, me, "view_all_grades");
            let adm = p.grants(p.account(c.account), me, "read_as_admin");
            (ok, adm)
        })
        .await?;
    if !authorized {
        return Ok(unauthorized(&call));
    }

    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let grouped = value_to_boolean(call.params.get("grouped"));

    let includes = includes_param(&call.params);
    let exclude_response_fields =
        ruby_array(&call.params, "exclude_response_fields").unwrap_or_default();
    let response_fields = ruby_array(&call.params, "response_fields");

    let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
    let student_ids = if grouped {
        // `@assignment.representatives(user: @current_user)`; without a group category
        // (or graded individually) that's `visible_students_for_speed_grader`
        let gc = asg.group_category_id.filter(|_| !asg.grade_group_students_individually);
        group_representative_ids(
            pool,
            asg.id,
            gc,
            &all_enrolls,
            viewer,
            is_acct_admin,
            "submissions index grouped representatives",
        )
        .await?
        .0
    } else {
        let vis = visible_student_enrollments(
            &all_enrolls,
            viewer,
            is_acct_admin,
            ctx.section_id,
            StudentScopeKind::Current,
        );
        unique_user_ids(&vis)
    };

    let sub_pairs = sdb::assignment_submissions_ordered_by_user(pool, asg.id, &student_ids).await?;

    // Note: when `include[]=visibility`, Rails uses `find_in_batches` (unpaginated, no Link header).
    if has_str(&includes, "visibility") {
        let sub_ids: Vec<i64> = sub_pairs.iter().map(|(sid, _)| *sid).collect();
        let rendered = render_submissions_batch(
            &call,
            ctx.course.id,
            &sub_ids,
            &[asg.id],
            &[],
            &includes,
            response_fields.as_deref(),
            &exclude_response_fields,
            false,
        )
        .await?;
        let out: Vec<Value> = sub_ids
            .iter()
            .filter_map(|id| rendered.get(id).cloned())
            .collect();
        return Ok(call.json(Value::Array(out)));
    }

    let Some(page) = Page::from_params(&call.params, sub_pairs.len()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let page_slice = page.slice(&sub_pairs);
    let sub_ids: Vec<i64> = page_slice.iter().map(|(sid, _)| *sid).collect();

    let rendered = render_submissions_batch(
        &call,
        ctx.course.id,
        &sub_ids,
        &[asg.id],
        &[],
        &includes,
        response_fields.as_deref(),
        &exclude_response_fields,
        false,
    )
    .await?;

    let out: Vec<Value> = sub_ids
        .iter()
        .filter_map(|id| rendered.get(id).cloned())
        .collect();
    let base_url = format!(
        "{}{}/assignments/{}/submissions",
        call.origin,
        ctx.context_prefix(),
        asg.id
    );
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

// ---------------------------------------------------------------------------
// 3. `submissions_api#show` and `#show_anonymous`
// ---------------------------------------------------------------------------

/// `submissions_api#show` for a student with no submission row: Rails renders the unsaved
/// `Submission.new(assignment:, user:)`, whose attributes are all defaults. Ported for graders
/// and the includes that render empty; everything else stays with Rails.
async fn unsaved_submission_show(
    call: &Call,
    course_id: i64,
    asg: &sdb::AssignmentLookup,
    target_uid: i64,
    viewer: i64,
) -> Outcome {
    let includes = includes_param(&call.params);
    let gscope = GroupScope {
        users: vec![UserId(viewer), UserId(target_uid)],
        courses: vec![CourseId(course_id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(call, &gscope, &CourseworkScope::default(), None).await?;
    let (manage, view_all, read_as_admin, is_observer) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course_id)];
            let me = Some(UserId(viewer));
            let obs = p.facts.enrollments.iter().any(|e| {
                e.user == UserId(viewer)
                    && e.course == CourseId(course_id)
                    && e.kind == canvas_policy::facts::EnrollmentType::Observer
                    && e.workflow_state == "active"
                    && e.associated_user == Some(UserId(target_uid))
            });
            (
                p.grants(c, me, "manage_grades"),
                p.grants(c, me, "view_all_grades"),
                p.grants(c, me, "read_as_admin"),
                obs,
            )
        })
        .await?;
    let can_read = (manage || view_all) && (manage || read_as_admin) || viewer == target_uid || is_observer;
    if !can_read {
        return Ok(unauthorized(call));
    }
    let attempt = json!({
        "id": null, "user_id": target_uid, "url": null, "score": null, "grade": null,
        "excused": null, "attempt": null, "submission_type": null, "submitted_at": null,
        "body": null, "assignment_id": asg.id, "graded_at": null,
        "grade_matches_current_submission": true, "grader_id": null, "workflow_state": null,
        "late_policy_status": null, "points_deducted": null, "grading_period_id": null,
        "cached_due_date": null, "extra_attempts": null, "posted_at": null,
        "redo_request": false, "sticker": null, "custom_grade_status_id": null,
        "late": false, "missing": false, "seconds_late": 0, "entered_grade": null,
        "entered_score": null,
        "preview_url": format!(
            "{}/courses/{}/assignments/{}/submissions/{target_uid}?preview=1&version=0",
            call.origin, course_id, asg.id
        ),
    });
    let mut hash = attempt.as_object().cloned().unwrap_or_default();
    if has_str(&includes, "submission_history") {
        hash.insert("submission_history".into(), Value::Array(vec![attempt.clone()]));
    }
    if has_str(&includes, "submission_comments") {
        hash.insert("submission_comments".into(), json!([]));
    }
    if has_str(&includes, "submission_html_comments") {
        hash.insert("submission_html_comments".into(), json!([]));
    }
    if has_str(&includes, "provisional_grades") && asg.moderated_grading {
        hash.insert("provisional_grades".into(), json!([]));
    }
    if has_str(&includes, "visibility") {
        hash.insert("visibility".into(), json!(true));
    }
    if has_str(&includes, "read_status") {
        hash.insert("read_status".into(), json!("read"));
    }
    if let Some(fields) = ruby_array(&call.params, "response_fields") {
        hash.retain(|k, _| fields.iter().any(|f| f == k));
    }
    if let Some(excl) = ruby_array(&call.params, "exclude_response_fields") {
        hash.retain(|k, _| !excl.iter().any(|f| f == k));
    }
    Ok(call.json(Value::Object(hash)))
}

async fn group_representative_ids(
    pool: &canvas_db::PgPool,
    assignment_id: i64,
    group_category_id: Option<i64>,
    all_enrolls: &[sdb::CourseEnrollmentRow],
    viewer: i64,
    is_acct_admin: bool,
    _why: &'static str,
) -> Result<(Vec<i64>, i64), Fallback> {
    let inputs = sdb::representative_inputs(pool, assignment_id, group_category_id.unwrap_or(0)).await?;
    if group_category_id.is_none() {
        let visible = unique_user_ids(&visible_student_enrollments(
            all_enrolls,
            viewer,
            is_acct_admin,
            None,
            StudentScopeKind::Accepted { include_inactive: true, include_completed: false },
        ));
        return Ok((visible, 0));
    }
    let blank = |t: &Option<String>| -> bool {
        let Some(raw) = t.as_deref().filter(|r| !r.trim().is_empty()) else { return true };
        canvas_db::serializer_assignment_rows::parse_yaml_hash(Some(raw))
            .map(|m| m.is_empty())
            .unwrap_or(true)
    };
    let mut with_plagiarism = HashSet::new();
    for (uid, _, tii, _) in &inputs.submissions {
        if (inputs.turnitin_enabled || inputs.vericite_enabled) && !blank(tii) {
            with_plagiarism.insert(*uid);
        }
    }
    let mut state: HashMap<i64, &str> = HashMap::new();
    for e in all_enrolls.iter().filter(|e| {
        matches!(e.kind.as_str(), "StudentEnrollment" | "StudentViewEnrollment")
            && !matches!(e.workflow_state.as_str(), "rejected" | "deleted")
    }) {
        state.insert(e.user_id, e.workflow_state.as_str());
    }
    let mut visible: Vec<i64> = unique_user_ids(&visible_student_enrollments(
        all_enrolls,
        viewer,
        is_acct_admin,
        None,
        StudentScopeKind::Accepted { include_inactive: true, include_completed: false },
    ));
    if inputs.only_visible_to_overrides {
        let vis_set: HashSet<i64> = inputs.submissions.iter().map(|(u, _, _, _)| *u).collect();
        if !vis_set.is_empty() {
            visible.retain(|u| vis_set.contains(u));
        }
    }
    let names: HashMap<i64, (Option<String>, Option<String>)> = sdb::user_sortable_names(pool, &visible)
        .await?
        .into_iter()
        .map(|(id, n, sn)| (id, (n, sn)))
        .collect();
    let state: HashMap<i64, String> = state.into_iter().map(|(k, v)| (k, v.to_string())).collect();
    let groups = crate::routes::speedgrader::common::pick_representatives(
        &inputs,
        &visible,
        &state,
        &names,
        &with_plagiarism,
    );
    let reps: Vec<i64> = groups.iter().map(|g| g.rep).collect();
    Ok((reps, inputs.group_count))
}

async fn provisional_grades_for(
    call: &Call,
    perm: &mut SubPerm<'_>,
    course_id: i64,
    rows: &AssignmentRows,
    sub_ids: &[i64],
    includes: &[String],
    viewer: Option<i64>,
) -> Result<HashMap<i64, Value>, Fallback> {
    let Some(viewer) = viewer else { return Ok(HashMap::new()) };
    let pairs: Vec<(i64, i64)> = sub_ids
        .iter()
        .filter_map(|sid| rows.submissions.get(sid))
        .map(|s| (s.assignment_id, s.user_id))
        .collect();
    let asg_ids: Vec<i64> = pairs.iter().map(|(a, _)| *a).collect::<BTreeSet<_>>().into_iter().collect();
    let pool = call.ctx.app.db.default_pool();
    let data = crate::routes::speedgrader::common::load_api_provisional_grades(pool, course_id, &asg_ids, &pairs)
        .await?;
    let origin = call.origin.clone();
    let mut map = perm
        .ask(|p| crate::routes::speedgrader::common::api_provisional_grades_json(p, &origin, &data, viewer))
        .await?;
    let inc_comments = has_str(includes, "submission_comments");
    let inc_ra = has_str(includes, "rubric_assessment");
    let inc_croc = has_str(includes, "crocodoc_urls");
    if inc_comments || inc_ra || inc_croc {
        let ek = sub_encryption_key(call)?.to_string();
        let query_tok = call.params.get("access_token").map(str::to_string);
        for d in &data {
            for sub in &d.submissions {
                let Some(Value::Array(arr)) = map.get_mut(&sub.id) else { continue };
                let cmts = if inc_comments {
                    canvas_db::speedgrader_rows::all_comments_for_submissions(pool, &[sub.id]).await?
                } else {
                    vec![]
                };
                let atts = if inc_croc {
                    let mut ids = Vec::new();
                    if let Some(a) = sub.attachment_id { ids.push(a); }
                    if let Some(raw) = sub.attachment_ids.as_deref() {
                        for p in raw.split(',') {
                            if let Ok(id) = p.trim().parse::<i64>() {
                                if !ids.contains(&id) { ids.push(id); }
                            }
                        }
                    }
                    canvas_db::speedgrader_rows::attachments_for_download_by_ids(pool, &ids).await?
                } else {
                    vec![]
                };
                for item in arr.iter_mut() {
                    let Some(obj) = item.as_object_mut() else { continue };
                    let pg_id = obj.get("provisional_grade_id").and_then(Value::as_i64).unwrap_or(0);
                    if inc_comments {
                        let list: Vec<Value> = cmts
                            .iter()
                            .filter(|c| c.provisional_grade_id == Some(pg_id) || c.provisional_grade_id.is_none())
                            .map(|c| {
                                json!({
                                    "id": c.id,
                                    "comment": c.comment,
                                    "author_id": c.author_id,
                                    "author_name": c.author_name,
                                    "created_at": canvas_serializers::time(c.created_at),
                                    "provisional_grade_id": c.provisional_grade_id,
                                    "draft": c.draft,
                                })
                            })
                            .collect();
                        obj.insert("submission_comments".into(), Value::Array(list));
                    }
                    if inc_ra && obj.contains_key("scorer_id") {
                        let ras = canvas_db::speedgrader_rows::rubric_assessments_for_provisional_grade(pool, pg_id).await?;
                        let list: Vec<Value> = ras
                            .into_iter()
                            .map(|ra| {
                                json!({
                                    "id": ra.id,
                                    "rubric_id": ra.rubric_id,
                                    "rubric_association_id": ra.rubric_association_id,
                                    "score": ra.score,
                                    "artifact_type": ra.artifact_type,
                                    "artifact_id": ra.artifact_id,
                                    "assessor_id": ra.assessor_id,
                                    "user_id": ra.user_id,
                                    "assessment_type": ra.assessment_type,
                                })
                            })
                            .collect();
                        obj.insert("rubric_assessments".into(), Value::Array(list));
                    }
                    if inc_croc {
                        let urls: Vec<Value> = atts
                            .iter()
                            .map(|a| {
                                let mut entries = serde_json::Map::new();
                                entries.insert("enable_annotations".into(), json!(true));
                                let u = canvas_serializers::attachment::canvadoc_session_url(
                                    entries,
                                    Some(viewer),
                                    a.id,
                                    &ek,
                                    query_tok.as_deref(),
                                );
                                json!({ "attachment_id": a.id, "canvadoc_url": u })
                            })
                            .collect();
                        obj.insert("crocodoc_urls".into(), Value::Array(urls));
                    }
                }
            }
        }
    }
    Ok(map)
}

/// For `include[]=peer_review_submissions`: the peer review sub assignment submissions
/// `PeerReviewSubmissionSerializer` would nest (`where(workflow_state: %w[submitted graded]).first`)
/// that `rows` doesn't have yet.
async fn nested_peer_review_submission_ids(
    pool: &canvas_db::PgPool,
    rows: &AssignmentRows,
    includes: &[String],
) -> Result<Vec<i64>, Fallback> {
    if !has_str(includes, "peer_review_submissions") || rows.peer_review_subs.is_empty() {
        return Ok(vec![]);
    }
    let prsa_ids: Vec<i64> = rows.peer_review_subs.values().copied().collect();
    let user_ids: Vec<i64> = rows.submissions.values().map(|s| s.user_id).collect::<BTreeSet<_>>().into_iter().collect();
    let mut first: BTreeMap<(i64, i64), i64> = BTreeMap::new();
    for m in sdb::sub_assignment_submission_metas(pool, &prsa_ids, &user_ids).await? {
        if matches!(m.workflow_state.as_str(), "submitted" | "graded") {
            let e = first.entry((m.assignment_id, m.user_id)).or_insert(m.id);
            *e = (*e).min(m.id);
        }
    }
    Ok(first.into_values().filter(|id| !rows.submissions.contains_key(id)).collect())
}

async fn show_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    raw_target: String,
    anonymous: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;

    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let (sub_id, target_uid) = if anonymous {
        let anon_clean = super::strip_json_suffix(&raw_target);
        let Some((sid, uid)) =
            sdb::submission_by_assignment_and_anon_id(pool, asg.id, anon_clean).await?
        else {
            return Ok(call.error(ApiError::NotFound));
        };
        if let Some(sec_id) = ctx.section_id {
            let all = sdb::course_enrollments(pool, ctx.course.id).await?;
            if !all.iter().any(|e| e.course_section_id == sec_id && e.user_id == uid) {
                return Ok(call.error(ApiError::NotFound));
            }
        }
        (sid, uid)
    } else {
        let uid = match get_user_considering_section(&call, &ctx, &raw_target).await? {
            Ok(u) => u,
            Err(r) => return Ok(r),
        };
        let Some(sid) = sdb::submission_id_for_assignment_and_user(pool, asg.id, uid).await? else {
            // `submission_for_student` is `first_or_initialize`: an unsaved `Submission.new`
            return unsaved_submission_show(&call, ctx.course.id, &asg, uid, viewer).await;
        };
        (sid, uid)
    };

    let includes = includes_param(&call.params);
    let exclude_response_fields =
        ruby_array(&call.params, "exclude_response_fields").unwrap_or_default();
    let response_fields = ruby_array(&call.params, "response_fields");

    // Load rows + policy for authorization (`@submission.grants_right?(:read)` and assignment visibility)
    let now = call.ctx.clock.now_naive();
    let (cp, cp_asgs, cp_subs) =
        super::checkpoints::preload(&call, ctx.course.id, &[(asg.id, sub_id, target_uid)]).await?;
    let need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: [vec![asg.id], cp_asgs].concat(),
        submissions: [vec![sub_id], cp_subs].concat(),
        viewer: Some(viewer),
        include_needs_grading: has_str(&includes, "assignment"),
        ..AssignmentNeed::default()
    };
    let tmp_rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let extras_need = SubmissionExtrasNeed {
        submissions: vec![sub_id],
        assignments: vec![asg.id],
        include_comments: true,
        include_attachments: true,
        include_canvadoc_id: has_str(&includes, "canvadoc_document_id"),
        include_rubric_assessment: has_str(&includes, "rubric_assessment"),
        include_full_rubric_assessment: has_str(&includes, "full_rubric_assessment"),
        include_history: has_str(&includes, "submission_history"),
        include_read_state: has_str(&includes, "read_state"),
        viewer: Some(viewer),
        ..SubmissionExtrasNeed::default()
    };
    let mut extras = SubmissionExtrasRows::load(pool, &extras_need, &tmp_rows.submissions, domain_root)
        .await?;

    let nested = nested_peer_review_submission_ids(pool, &tmp_rows, &includes).await?;
    let mut rows = if extras.extra_user_ids.is_empty() && nested.is_empty() {
        tmp_rows
    } else {
        let mut need2 = need;
        need2.users.extend(extras.extra_user_ids.iter().copied());
        need2.submissions.extend(nested);
        AssignmentRows::load(pool, &need2, domain_root, now).await?
    };
    super::checkpoints::finish(&mut rows, cp);
    crate::user_content::prerender_submissions(&call, &mut rows, Some(viewer)).await;

    let (gscope, cw_scope) = rows.policy_scopes(Some(viewer), domain_root);
    let fscope = extras.files_scope(Some(viewer), domain_root);
    let mut perm = SubPerm::load(&call, &gscope, &cw_scope, Some(&fscope)).await?;
    if has_str(&includes, "peer_review_submissions") {
        let on = perm.course_feature_enabled(ctx.course.id, "peer_review_allocation_and_grading").await?;
        extras.load_peer_review_submissions(pool, &rows, on).await?;
    }
    if has_str(&includes, "provisional_grades") {
        extras.provisional_grades_json = Some(
            provisional_grades_for(&call, &mut perm, ctx.course.id, &rows, &[sub_id], &includes, Some(viewer)).await?,
        );
    }

    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;
    let check = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            let ps = p.facts.coursework.submissions.get(&sub_id);
            let can_read = ps.is_some_and(|s| p.grants(s, me, "read"));
            if !can_read {
                return Ok::<_, canvas_serializers::Unported>(Err(false));
            }
            let admin_or_grade = p.grants(c, me, "read_as_admin") || p.grants(c, me, "manage_grades");
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let a_row = &rows.assignments[&asg.id];
            let visible = admin_or_grade || av.assignment_visible_to_user(a_row, Some(viewer));
            if !visible {
                return Ok(Err(true));
            }
            let (json_map, mark_read) = full_submission_json(
                &av,
                &extras,
                &SubmissionArgs {
                    submission: sub_id,
                    assignment: asg.id,
                    includes: &includes,
                    response_fields: response_fields.as_deref(),
                    exclude_response_fields: &exclude_response_fields,
                    anonymize_user_id: anonymous,
                },
            )?;
            Ok(Ok((Value::Object(json_map), mark_read, assignment_post_manually(&av, a_row))))
        })
        .await??;

    match check {
        Err(false) => Ok(unauthorized(&call)),
        Err(true) => Ok(call.error(ApiError::Json(
            StatusCode::FORBIDDEN,
            json!({
                "status": "unauthorized",
                "errors": [{ "message": "You cannot access this submission." }]
            }),
        ))),
        Ok((val, mark_read, post_manually)) => {
            if mark_read {
                let s = &rows.submissions[&sub_id];
                let content_posted = if post_manually { s.posted_at.is_some() } else { true };
                sdb::update_stream_item_instances_read_state(pool, sub_id, viewer, "read").await?;
                sdb::participate_submission(
                    pool,
                    sub_id,
                    ctx.course.id,
                    viewer,
                    ctx.course.root_account_id,
                    "grade",
                    "read",
                    content_posted,
                    now,
                )
                .await?;
            }
            Ok(call.json(val))
        }
    }
}

// ---------------------------------------------------------------------------
// 4. `submissions_api#gradeable_students` & `#multiple_gradeable_students`
// ---------------------------------------------------------------------------

async fn gradeable_students_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let includes = includes_param(&call.params);
    let include_pg = has_str(&includes, "provisional_grades");
    let include_crocodoc = include_pg && has_str(&includes, "crocodoc_urls");

    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let (authorized, is_acct_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            (
                p.grants(c, me, "manage_grades") || p.grants(c, me, "view_all_grades"),
                p.grants(p.account(c.account), me, "read_as_admin"),
            )
        })
        .await?;
    if !authorized {
        return Ok(unauthorized(&call));
    }

    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    // If `include[]=provisional_grades`, check `Assignment#permits_moderation?(@current_user)`
    let sg_asg_opt = if include_pg {
        let Some(sga) =
            canvas_db::speedgrader_rows::assignment_in_course(pool, ctx.course.id, asg.id, false)
                .await?
        else {
            return Ok(call.error(ApiError::NotFound));
        };
        let sg_scope = GroupScope {
            users: vec![UserId(viewer)],
            accounts: vec![
                AccountId(ctx.course.account_id),
                AccountId(ctx.course.root_account_id),
                AccountId(domain_root),
            ],
            courses: vec![CourseId(ctx.course.id)],
            ..GroupScope::default()
        };
        let mut sg_perm =
            super::super::speedgrader::common::SgPerm::load_from_ctx(&call.ctx, &sg_scope).await?;
        let permitted = sg_perm
            .ask(|p| super::super::speedgrader::common::permits_moderation(p, &sga, viewer))
            .await?;
        if !permitted {
            return Ok(unauthorized(&call));
        }
        Some(sga)
    } else {
        None
    };

    let allow_new_anonymous_id = value_to_boolean(call.params.get("allow_new_anonymous_id"));
    let can_view_student_names = if allow_new_anonymous_id && asg.anonymous_grading.unwrap_or(false) {
        // Check `Assignment#can_view_student_names?(viewer)` via `assignment_anonymize_students`:
        let need = AssignmentNeed {
            course: Some(ctx.course.id),
            assignments: vec![asg.id],
            viewer: Some(viewer),
            ..AssignmentNeed::default()
        };
        let arows = AssignmentRows::load(pool, &need, domain_root, now).await?;
        let (gs, cw) = arows.policy_scopes(Some(viewer), domain_root);
        let ek = sub_encryption_key(&call)?.to_string();
        let jk = sub_jwt_key()?;
        let mut aperm = SubPerm::load(&call, &gs, &cw, None).await?;
        aperm
            .ask(|p| {
                let v = view(&call, p, &arows.base);
                let av = AssignmentView {
                    view: &v,
                    rows: &arows,
                    encryption_key: &ek,
                    jwt_key: jk,
                };
                !assignment_anonymize_students(&av, &arows.assignments[&asg.id])
            })
            .await?
    } else {
        true
    };

    let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
    let vis = visible_student_enrollments(
        &all_enrolls,
        viewer,
        is_acct_admin,
        None,
        StudentScopeKind::Accepted {
            include_inactive: true,
            include_completed: false,
        },
    );
    let student_ids = unique_user_ids(&vis);

    let sort_by_name = call.params.get("sort") == Some("name");
    let descending = call
        .params
        .get("order")
        .is_some_and(|o| o.eq_ignore_ascii_case("desc"));

    let sub_rows = sdb::gradeable_student_submissions(
        pool,
        asg.id,
        &student_ids,
        sort_by_name,
        can_view_student_names,
        descending,
    )
    .await?;

    let Some(page) = Page::from_params(&call.params, sub_rows.len()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let slice = page.slice(&sub_rows);

    let mut out: Vec<Value> = if can_view_student_names {
        let uids: Vec<i64> = slice.iter().map(|(_, uid, _)| *uid).collect();
        let need = Need {
            course: Some(ctx.course.id),
            users: uids.clone(),
            viewer: Some(viewer),
            ..Need::default()
        };
        let rows = Rows::load(pool, &need, domain_root).await?;
        let gs = rows.policy_scope(Some(viewer), domain_root);
        let mut uperm = SubPerm::load(&call, &gs, &CourseworkScope::default(), None).await?;
        uperm
            .ask(|p| {
                let v = view(&call, p, &rows);
                let mut arr = Vec::with_capacity(slice.len());
                for (_, uid, _) in slice {
                    arr.push(Value::Object(v.user_display_json(
                        *uid,
                        Some(ctx.course.id),
                        &[],
                    )?));
                }
                Ok::<_, canvas_serializers::Unported>(arr)
            })
            .await??
    } else {
        let extras_need = SubmissionExtrasNeed {
            assignments: vec![asg.id],
            include_anonymous_identities: true,
            ..SubmissionExtrasNeed::default()
        };
        let extras =
            SubmissionExtrasRows::load(pool, &extras_need, &HashMap::new(), domain_root).await?;
        let mut arr = Vec::with_capacity(slice.len());
        for (_, uid, anon) in slice {
            arr.push(Value::Object(anonymous_user_display_json(
                &extras,
                asg.id,
                *uid,
                anon.as_deref(),
            )?));
        }
        arr
    };

    if let Some(ref sga) = sg_asg_opt {
        use super::super::speedgrader::common as sgc;
        use canvas_db::speedgrader_rows as sgdb;

        let slice_uids: Vec<i64> = slice.iter().map(|(_, uid, _)| *uid).collect();
        let slice_sub_ids: Vec<i64> = slice.iter().map(|(sid, _, _)| *sid).collect();
        let sg_subs = sgdb::submissions_for_assignment_and_users(pool, asg.id, &slice_uids).await?;
        let subs_by_id: HashMap<i64, sgdb::SgSubmission> =
            sg_subs.into_iter().map(|s| (s.id, s)).collect();

        let all_pgs = sgdb::provisional_grades_for_assignment(pool, asg.id).await?;
        let mut pgs_by_sub: HashMap<i64, Vec<sgdb::ProvisionalGradeRow>> = HashMap::new();
        for pg in all_pgs {
            pgs_by_sub.entry(pg.submission_id).or_default().push(pg);
        }

        let selections = sgdb::selections_for_assignment(pool, asg.id).await?;
        let selected_pg_ids: HashSet<i64> = selections
            .into_iter()
            .filter_map(|sel| sel.selected_provisional_grade_id)
            .collect();

        let mod_graders = sgdb::moderation_graders_for_assignment(pool, asg.id).await?;
        let grader_ids_to_anon: HashMap<i64, String> = mod_graders
            .into_iter()
            .map(|mg| (mg.user_id, mg.anonymous_id))
            .collect();

        let include_comments = has_str(&includes, "submission_comments");
        let include_ra = has_str(&includes, "rubric_assessment");

        let comments_by_sub: HashMap<i64, Vec<sgdb::SgCommentRow>> = if include_comments {
            let mut m: HashMap<i64, Vec<sgdb::SgCommentRow>> = HashMap::new();
            for c in sgdb::all_comments_for_submissions(pool, &slice_sub_ids).await? {
                if let Some(sid) = c.submission_id {
                    m.entry(sid).or_default().push(c);
                }
            }
            m
        } else {
            HashMap::new()
        };

        let mut ras_by_pg: HashMap<i64, Vec<sgdb::SgRubricAssessment>> = HashMap::new();
        let mut extra_user_ids: Vec<i64> = Vec::new();
        if include_ra {
            if let Some(assoc) = sgdb::active_rubric_association_for_assignment(pool, asg.id).await?
            {
                for ra in sgdb::rubric_assessments_for_association(
                    pool,
                    assoc.id,
                    "ModeratedGrading::ProvisionalGrade",
                    None,
                )
                .await?
                {
                    extra_user_ids.push(ra.assessor_id);
                    ras_by_pg.entry(ra.artifact_id).or_default().push(ra);
                }
            }
        }
        let users_by_id: HashMap<i64, sgdb::SgUserRow> = if extra_user_ids.is_empty() {
            HashMap::new()
        } else {
            sgdb::users_by_ids(pool, &extra_user_ids)
                .await?
                .into_iter()
                .map(|u| (u.id, u))
                .collect()
        };

        let avatars_enabled =
            sgc::account_service_enabled(pool, ctx.course.account_id, "avatars").await?
                && !sgc::grade_as_group(sga);
        let anon_students_flag = sgc::anonymize_students(pool, sga).await?;
        let enc_key = sub_encryption_key(&call)?.to_string();

        let student_ids_to_anon: HashMap<i64, Option<String>> = slice
            .iter()
            .map(|(_, uid, anon)| (*uid, anon.clone()))
            .collect();

        let sg_scope = GroupScope {
            users: vec![UserId(viewer)],
            accounts: vec![
                AccountId(ctx.course.account_id),
                AccountId(ctx.course.root_account_id),
                AccountId(domain_root),
            ],
            courses: vec![CourseId(ctx.course.id)],
            ..GroupScope::default()
        };
        let mut sg_perm = sgc::SgPerm::load_from_ctx(&call.ctx, &sg_scope).await?;
        let origin = call.origin.clone();
        let croc_ek = if include_crocodoc { sub_encryption_key(&call)?.to_string() } else { String::new() };
        let croc_tok = if include_crocodoc { call.params.get("access_token").map(str::to_string) } else { None };

        sg_perm
            .ask(|p| {
                let can_see_names = sgc::can_view_student_names(p, sga, viewer, anon_students_flag);
                let can_see_graders = sgc::can_view_other_grader_identities(p, sga, viewer);

                for (idx, (sub_id, uid, anon)) in slice.iter().enumerate() {
                    let Some(obj) = out.get_mut(idx).and_then(Value::as_object_mut) else {
                        continue;
                    };
                    let mut pgs = pgs_by_sub.get(sub_id).cloned().unwrap_or_default();
                    // `submission.provisional_grades.find(&:selection)`
                    let selected_pg_id = pgs
                        .iter()
                        .find(|pg| selected_pg_ids.contains(&pg.id))
                        .map(|pg| pg.id);
                    obj.insert("in_moderation_set".into(), json!(selected_pg_id.is_some()));
                    obj.insert("selected_provisional_grade_id".into(), json!(selected_pg_id));

                    // `permits_moderation?` is already verified true here:
                    // `provisional_grades.sort_by { |pg| pg.final ? CanvasSort::Last : pg.created_at }`
                    pgs.sort_by(|a, b| {
                        a.r#final
                            .cmp(&b.r#final)
                            .then_with(|| a.created_at.cmp(&b.created_at))
                            .then_with(|| a.id.cmp(&b.id))
                    });

                    let sg_url = if can_see_names {
                        format!(
                            "{origin}/courses/{}/gradebook/speed_grader?assignment_id={}&student_id={uid}",
                            sga.context_id, sga.id
                        )
                    } else {
                        let a_str = anon.as_deref().unwrap_or("");
                        format!(
                            "{origin}/courses/{}/gradebook/speed_grader?anonymous_id={a_str}&assignment_id={}",
                            sga.context_id, sga.id
                        )
                    };

                    let mut pg_vals = Vec::with_capacity(pgs.len());
                    if let Some(sg_sub) = subs_by_id.get(sub_id) {
                        for pg in &pgs {
                            let mut pg_obj = sgc::provisional_grade_attributes(pg, sg_sub);
                            pg_obj.insert("speedgrader_url".into(), json!(sg_url));
                            if include_comments {
                                // `ProvisionalGrade#submission_comments`:
                                // `submission.all_submission_comments.select { |c| c.provisional_grade_id == id || c.provisional_grade_id.nil? }`
                                let cmts: Vec<&sgdb::SgCommentRow> = comments_by_sub
                                    .get(sub_id)
                                    .map(|v| {
                                        v.iter()
                                            .filter(|c| {
                                                c.provisional_grade_id == Some(pg.id)
                                                    || c.provisional_grade_id.is_none()
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                let c_json = sgc::anonymous_moderated_submission_comments_json(
                                    p,
                                    sga,
                                    &cmts,
                                    viewer,
                                    avatars_enabled,
                                    anon_students_flag,
                                    &enc_key,
                                    &student_ids_to_anon,
                                    &grader_ids_to_anon,
                                    &users_by_id,
                                );
                                pg_obj.insert("submission_comments".into(), Value::Array(c_json));
                            }
                            if can_see_graders {
                                if include_ra {
                                    let ras: Vec<Value> = ras_by_pg
                                        .get(&pg.id)
                                        .map(|v| {
                                            v.iter()
                                                .map(|ra| {
                                                    Value::Object(sgc::rubric_assessment_as_json(
                                                        ra,
                                                        &users_by_id,
                                                    ))
                                                })
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    pg_obj.insert("rubric_assessments".into(), Value::Array(ras));
                                }
                            } else {
                                pg_obj.shift_remove("scorer_id");
                                let anon_g = grader_ids_to_anon.get(&pg.scorer_id).cloned();
                                pg_obj.insert("anonymous_grader_id".into(), json!(anon_g));
                            }
                            if include_crocodoc && can_see_names {
                                let mut att_ids: Vec<i64> = Vec::new();
                                if let Some(a) = sg_sub.attachment_id { att_ids.push(a); }
                                if let Some(raw) = sg_sub.attachment_ids.as_deref() {
                                    for part in raw.split(',') {
                                        if let Ok(id) = part.trim().parse::<i64>() {
                                            if !att_ids.contains(&id) { att_ids.push(id); }
                                        }
                                    }
                                }
                                let urls: Vec<Value> = att_ids
                                    .into_iter()
                                    .map(|aid| {
                                        let mut entries = serde_json::Map::new();
                                        entries.insert("enable_annotations".into(), json!(true));
                                        let u = canvas_serializers::attachment::canvadoc_session_url(
                                            entries,
                                            Some(viewer),
                                            aid,
                                            &croc_ek,
                                            croc_tok.as_deref(),
                                        );
                                        json!({ "attachment_id": aid, "canvadoc_url": u })
                                    })
                                    .collect();
                                pg_obj.insert("crocodoc_urls".into(), Value::Array(urls));
                            }
                            pg_vals.push(Value::Object(pg_obj));
                        }
                    }
                    obj.insert("provisional_grades".into(), Value::Array(pg_vals));
                }
            })
            .await?;
    }

    let base_url = format!(
        "{}/api/v1/courses/{}/assignments/{}/gradeable_students",
        call.origin, ctx.course.id, asg.id
    );
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

async fn multiple_gradeable_students_action(
    call: Call,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, Some(&raw_course), None).await? {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let (authorized, is_acct_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            (
                p.grants(c, me, "manage_grades") || p.grants(c, me, "view_all_grades"),
                p.grants(p.account(c.account), me, "read_as_admin"),
            )
        })
        .await?;
    if !authorized {
        return Ok(unauthorized(&call));
    }

    let raw_asgs = ruby_array(&call.params, "assignment_ids").unwrap_or_default();
    let req_asg_ids: Vec<i64> = raw_asgs
        .iter()
        .filter_map(|s| s.parse::<i64>().ok())
        .collect();

    let asg_ids = if req_asg_ids.is_empty() {
        sdb::published_course_assignment_ids(pool, ctx.course.id, None, false).await?
    } else {
        sdb::published_course_assignment_ids(pool, ctx.course.id, Some(&req_asg_ids), false).await?
    };

    let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
    let vis = visible_student_enrollments(
        &all_enrolls,
        viewer,
        is_acct_admin,
        None,
        StudentScopeKind::Accepted {
            include_inactive: false,
            include_completed: false,
        },
    );
    let candidate_students = unique_user_ids(&vis);

    // Compute per-student visible assignment IDs
    let vis_need = AssignmentNeed {
        course: Some(ctx.course.id),
        assignments: asg_ids.clone(),
        users: candidate_students.clone(),
        viewer: Some(viewer),
        ..AssignmentNeed::default()
    };
    let arows = AssignmentRows::load(pool, &vis_need, domain_root, now).await?;
    let (gs, cw) = arows.policy_scopes(Some(viewer), domain_root);
    let ek = sub_encryption_key(&call)?.to_string();
    let jk = sub_jwt_key()?;
    let mut vperm = SubPerm::load(&call, &gs, &cw, None).await?;
    let (eligible_students, vis_by_user): (Vec<i64>, HashMap<i64, Vec<i64>>) = vperm
        .ask(|p| {
            let v = view(&call, p, &arows.base);
            let av = AssignmentView {
                view: &v,
                rows: &arows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let mut eligible = Vec::new();
            let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
            for &uid in &candidate_students {
                let mut visible_aids = Vec::new();
                for &aid in &asg_ids {
                    if let Some(a) = arows.assignments.get(&aid) {
                        if av.assignment_visible_to_user(a, Some(uid)) {
                            visible_aids.push(aid);
                        }
                    }
                }
                if !visible_aids.is_empty() {
                    eligible.push(uid);
                    map.insert(uid, visible_aids);
                }
            }
            (eligible, map)
        })
        .await?;

    let Some(page) = Page::from_params(&call.params, eligible_students.len()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let page_students = page.slice(&eligible_students);

    let out: Vec<Value> = vperm
        .ask(|p| {
            let v = view(&call, p, &arows.base);
            let mut arr = Vec::with_capacity(page_students.len());
            for &uid in page_students {
                let mut disp = v.user_display_json(uid, Some(ctx.course.id), &[])?;
                let aids = vis_by_user.get(&uid).cloned().unwrap_or_default();
                disp.insert("assignment_ids".into(), json!(aids));
                arr.push(Value::Object(disp));
            }
            Ok::<_, canvas_serializers::Unported>(arr)
        })
        .await??;

    let base_url = format!(
        "{}/api/v1/courses/{}/assignments/gradeable_students",
        call.origin, ctx.course.id
    );
    let link = page.link_header(&base_url, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

// ---------------------------------------------------------------------------
// 5. `submissions_api#submission_summary`
// ---------------------------------------------------------------------------

async fn submission_summary_action(
    call: Call,
    raw_course: Option<String>,
    raw_section: Option<String>,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let ctx = match resolve_course_or_section(&call, raw_course.as_deref(), raw_section.as_deref())
        .await?
    {
        Ok(c) => c,
        Err(r) => return Ok(r),
    };
    if let Some(unauth) = require_user(&call)? {
        return Ok(unauth);
    }
    english_context(&call, &ctx.course).await?;

    let viewer = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let gscope = GroupScope {
        users: vec![UserId(viewer)],
        courses: vec![CourseId(ctx.course.id)],
        ..GroupScope::default()
    };
    let mut perm = SubPerm::load(&call, &gscope, &CourseworkScope::default(), None).await?;
    let (authorized, is_acct_admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(ctx.course.id)];
            let me = Some(UserId(viewer));
            (
                p.grants(c, me, "manage_grades") || p.grants(c, me, "view_all_grades"),
                p.grants(p.account(c.account), me, "read_as_admin"),
            )
        })
        .await?;
    if !authorized {
        return Ok(unauthorized(&call));
    }

    let asg_id = parse_local_id(&raw_asg)?;
    let Some(asg) = sdb::find_active_assignment(pool, ctx.course.id, asg_id, false).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let should_group = value_to_boolean(call.params.get("grouped"))
        && asg.group_category_id.is_some()
        && !asg.grade_group_students_individually;
    let include_deactivated = value_to_boolean(call.params.get("include_deactivated"));
    let all_enrolls = sdb::course_enrollments(pool, ctx.course.id).await?;
    let grouped_reps = if should_group {
        Some(
            group_representative_ids(
                pool,
                asg.id,
                asg.group_category_id,
                &all_enrolls,
                viewer,
                is_acct_admin,
                "submission_summary grouped representatives",
            )
            .await?,
        )
    } else {
        None
    };

    let student_ids: Vec<i64> = if let Some((reps, _)) = &grouped_reps {
        reps.clone()
    } else if include_deactivated {
        let vis = visible_student_enrollments(
            &all_enrolls,
            viewer,
            is_acct_admin,
            None,
            StudentScopeKind::Accepted {
                include_inactive: true,
                include_completed: false,
            },
        );
        vis.iter()
            .filter(|e| {
                e.kind != "StudentViewEnrollment"
                    && matches!(e.workflow_state.as_str(), "active" | "inactive")
            })
            .map(|e| e.user_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    } else {
        let vis = visible_student_enrollments(
            &all_enrolls,
            viewer,
            is_acct_admin,
            None,
            StudentScopeKind::Current,
        );
        let active_real: Vec<i64> = vis
            .iter()
            .filter(|e| e.kind != "StudentViewEnrollment" && e.workflow_state == "active")
            .map(|e| e.user_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        // Filter by `@assignment.students_with_visibility`
        let need = AssignmentNeed {
            course: Some(ctx.course.id),
            assignments: vec![asg.id],
            users: active_real.clone(),
            viewer: Some(viewer),
            ..AssignmentNeed::default()
        };
        let arows = AssignmentRows::load(pool, &need, domain_root, now).await?;
        let (gs, cw) = arows.policy_scopes(Some(viewer), domain_root);
        let ek = sub_encryption_key(&call)?.to_string();
        let jk = sub_jwt_key()?;
        let mut vperm = SubPerm::load(&call, &gs, &cw, None).await?;
        vperm
            .ask(|p| {
                let v = view(&call, p, &arows.base);
                let av = AssignmentView {
                    view: &v,
                    rows: &arows,
                    encryption_key: &ek,
                    jwt_key: jk,
                };
                let a = &arows.assignments[&asg.id];
                active_real
                    .iter()
                    .copied()
                    .filter(|&uid| av.assignment_visible_to_user(a, Some(uid)))
                    .collect()
            })
            .await?
    };

    let (graded, ungraded) =
        sdb::submission_summary_counts(pool, ctx.course.id, asg.id, &student_ids).await?;
    // `group_category.groups.count` when grouped
    let total = grouped_reps.map_or(student_ids.len() as i64, |(_, groups)| groups);
    let not_submitted = total - graded - ungraded;

    Ok(call.json(json!({
        "graded": graded,
        "ungraded": ungraded,
        "not_submitted": not_submitted
    })))
}

// ---------------------------------------------------------------------------
// Shared batch submission renderer (with `read_state` mark-read support)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub(crate) async fn render_submissions_batch(
    call: &Call,
    course_id: i64,
    sub_ids: &[i64],
    asg_ids: &[i64],
    extra_users: &[i64],
    includes: &[String],
    response_fields: Option<&[String]>,
    exclude_response_fields: &[String],
    anonymize_user_id: bool,
) -> Result<HashMap<i64, Value>, Fallback> {
    render_submissions_batch_as(
        call, course_id, sub_ids, asg_ids, extra_users, includes, response_fields, exclude_response_fields,
        anonymize_user_id, &[],
    )
    .await
}

/// [`render_submissions_batch`], rendering each `(submission, assignment)` in
/// `as_assignment` against that assignment, as `submission_json(submission,
/// assignment)` does with `attempt.assignment = assignment` (the activity
/// stream renders a checkpoint's submission with its parent assignment).
/// Each such assignment must be in `asg_ids`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn render_submissions_batch_as(
    call: &Call,
    course_id: i64,
    sub_ids: &[i64],
    asg_ids: &[i64],
    extra_users: &[i64],
    includes: &[String],
    response_fields: Option<&[String]>,
    exclude_response_fields: &[String],
    anonymize_user_id: bool,
    as_assignment: &[(i64, i64)],
) -> Result<HashMap<i64, Value>, Fallback> {
    let repoint = |rows: &mut AssignmentRows| {
        for (sid, aid) in as_assignment {
            if let Some(s) = rows.submissions.get_mut(sid) {
                s.assignment_id = *aid;
            }
        }
    };
    if sub_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let viewer = call.ctx.login.as_ref().map(|l| l.user.id);
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: asg_ids.to_vec(),
        submissions: sub_ids.to_vec(),
        users: extra_users.to_vec(),
        viewer,
        include_needs_grading: has_str(includes, "assignment"),
        include_peer_review: has_str(includes, "peer_review_submissions"),
        ..AssignmentNeed::default()
    };
    let tmp_rows = AssignmentRows::load(pool, &need, domain_root, now).await?;

    let extras_need = SubmissionExtrasNeed {
        submissions: sub_ids.to_vec(),
        assignments: asg_ids.to_vec(),
        include_comments: has_str(includes, "submission_comments")
            || has_str(includes, "submission_html_comments")
            || has_str(includes, "has_postable_comments")
            || has_str(includes, "read_state"),
        include_attachments: !has_str(exclude_response_fields, "attachments"),
        include_canvadoc_id: has_str(includes, "canvadoc_document_id"),
        include_rubric_assessment: has_str(includes, "rubric_assessment"),
        include_full_rubric_assessment: has_str(includes, "full_rubric_assessment"),
        include_history: has_str(includes, "submission_history"),
        include_read_state: has_str(includes, "read_state"),
        viewer,
        ..SubmissionExtrasNeed::default()
    };
    let mut extras =
        SubmissionExtrasRows::load(pool, &extras_need, &tmp_rows.submissions, domain_root).await?;

    let nested = nested_peer_review_submission_ids(pool, &tmp_rows, includes).await?;
    let mut rows = if extras.extra_user_ids.is_empty() && nested.is_empty() {
        tmp_rows
    } else {
        let mut need2 = need;
        need2.users.extend(extras.extra_user_ids.iter().copied());
        need2.submissions.extend(nested);
        AssignmentRows::load(pool, &need2, domain_root, now).await?
    };
    repoint(&mut rows);
    // Discussion checkpoint parents and graded discussions: preload like `show`
    // (sub-assignments, `discussion_entries`), then reload with the
    // sub-assignments and their submissions.
    let parents: Vec<(i64, i64, i64)> = sub_ids
        .iter()
        .filter_map(|sid| rows.submissions.get(sid))
        .filter(|s| {
            rows.assignments.get(&s.assignment_id).is_some_and(|a| {
                a.has_sub_assignments
                    || a.submission_types.as_deref().is_some_and(|t| t.contains("discussion_topic"))
            })
        })
        .map(|s| (s.assignment_id, s.id, s.user_id))
        .collect();
    if !parents.is_empty() {
        let (cp, cp_asgs, cp_subs) = super::checkpoints::preload(call, course_id, &parents).await?;
        let mut need3 = AssignmentNeed {
            course: Some(course_id),
            assignments: [asg_ids.to_vec(), cp_asgs].concat(),
            submissions: [sub_ids.to_vec(), cp_subs].concat(),
            users: extra_users.to_vec(),
            viewer,
            include_needs_grading: has_str(includes, "assignment"),
            include_peer_review: has_str(includes, "peer_review_submissions"),
            ..AssignmentNeed::default()
        };
        need3.users.extend(extras.extra_user_ids.iter().copied());
        rows = AssignmentRows::load(pool, &need3, domain_root, now).await?;
        repoint(&mut rows);
        super::checkpoints::finish(&mut rows, cp);
    }

    // `course_json(..., ["html_url"])` names the course on `HostUrl.context_host`
    let scheme = call.origin.split_once("://").map_or("http", |(s, _)| s);
    rows.base.context_origin = crate::routes::modules::default_host(&call.ctx).map(|h| format!("{scheme}://{h}"));
    let (gscope, cw_scope) = rows.policy_scopes(viewer, domain_root);
    let fscope = extras.files_scope(viewer, domain_root);
    let mut perm = SubPerm::load(call, &gscope, &cw_scope, Some(&fscope)).await?;
    if has_str(includes, "peer_review_submissions") {
        let on = perm.course_feature_enabled(course_id, "peer_review_allocation_and_grading").await?;
        extras.load_peer_review_submissions(pool, &rows, on).await?;
    }

    if has_str(includes, "provisional_grades") {
        extras.provisional_grades_json =
            Some(provisional_grades_for(call, &mut perm, course_id, &rows, sub_ids, includes, viewer).await?);
    }

    let ek = sub_encryption_key(call)?.to_string();
    let jk = sub_jwt_key()?;
    let (rendered, to_mark_read): (HashMap<i64, Value>, Vec<(i64, bool)>) = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            let mut out = HashMap::with_capacity(sub_ids.len());
            let mut mark_ids = Vec::new();
            for &sid in sub_ids {
                let s = &rows.submissions[&sid];
                let a = &rows.assignments[&s.assignment_id];
                let (m, mark_read) = full_submission_json(
                    &av,
                    &extras,
                    &SubmissionArgs {
                        submission: sid,
                        assignment: s.assignment_id,
                        includes,
                        response_fields,
                        exclude_response_fields,
                        anonymize_user_id,
                    },
                )?;
                if mark_read {
                    let posted = if assignment_post_manually(&av, a) {
                        s.posted_at.is_some()
                    } else {
                        true
                    };
                    mark_ids.push((sid, posted));
                }
                out.insert(sid, Value::Object(m));
            }
            Ok::<_, canvas_serializers::Unported>((out, mark_ids))
        })
        .await??;

    if let Some(uid) = viewer {
        for (sid, content_posted) in to_mark_read {
            let root_acct = rows
                .assignments
                .get(&rows.submissions[&sid].assignment_id)
                .map_or(domain_root, |a| a.root_account_id);
            // write-safety: marks read; Rails' rerun finds it read
            sdb::update_stream_item_instances_read_state(pool, sid, uid, "read").await?;
            sdb::participate_submission(
                pool,
                sid,
                course_id,
                uid,
                root_acct,
                "grade",
                "read",
                content_posted,
                now,
            )
            .await?;
        }
    }

    Ok(rendered)
}

enum BmRawPage {
    First,
    Decoded(Value),
}

fn bm_json_token_encode(value: &Value) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.to_string().as_bytes())
}

fn bm_json_token_decode(token: &str) -> Option<Value> {
    use base64::Engine as _;
    let mut std = token.replace('-', "+").replace('_', "/");
    let rem = std.len() % 4;
    if rem != 0 {
        for _ in 0..(4 - rem) {
            std.push('=');
        }
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(std.as_bytes()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn bm_invalid_page_error() -> ApiError {
    ApiError::Json(
        StatusCode::BAD_REQUEST,
        json!({
            "status": "bad_request",
            "errors": [{"page": "Invalid page; please restart iteration and follow `next` links"}]
        }),
    )
}

fn bm_parse_raw_page(params: &crate::api::Params) -> Result<BmRawPage, ApiError> {
    let Some(page) = params.get("page") else {
        return Ok(BmRawPage::First);
    };
    if page == "first" {
        return Ok(BmRawPage::First);
    }
    if let Some(rest) = page.strip_prefix("bookmark:") {
        return Ok(match bm_json_token_decode(rest) {
            Some(v) => BmRawPage::Decoded(v),
            None => BmRawPage::First,
        });
    }
    if !page.is_empty() && page.bytes().all(|b| b.is_ascii_digit()) {
        if page.parse::<u128>().is_ok_and(|n| n > 1) {
            return Err(bm_invalid_page_error());
        }
    }
    Ok(BmRawPage::First)
}

fn bm_link_header(
    origin: &str,
    path: &str,
    params: &crate::api::Params,
    per_page: i64,
    current_page: &str,
    next_page: Option<&str>,
) -> String {
    let sep = if path.contains('?') { '&' } else { '?' };
    let mut base = format!("{origin}{path}{sep}");
    let query = params.to_query(&["page", "per_page", "access_token", "api_key"]);
    if !query.is_empty() {
        base.push_str(&query);
        base.push('&');
    }
    let last_page = next_page.is_none().then_some(current_page);
    let rels = [
        ("next", next_page),
        ("last", last_page),
        ("current", Some(current_page)),
        ("first", Some("first")),
    ];
    let mut kept = Vec::new();
    let mut size = 0;
    for (rel, val) in rels {
        let Some(v) = val else { continue };
        let link = format!("{base}page={v}&per_page={per_page}");
        if size + link.len() > 6 * 1024 {
            break;
        }
        size += link.len();
        kept.push((rel, link));
    }
    ["current", "next", "first", "last"]
        .iter()
        .filter_map(|r| kept.iter().find(|(k, _)| k == r))
        .map(|(r, l)| format!("<{l}>; rel=\"{r}\""))
        .collect::<Vec<_>>()
        .join(",")
}
