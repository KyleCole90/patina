//! Proof routes on the assignment/submission/group serializers:
//! - `GET /api/v1/courses/:course_id/assignment_groups` (`assignment_groups#index`)
//! - `GET /api/v1/courses/:course_id/assignments` (`assignments_api#index`)
//! - `GET /api/v1/courses/:course_id/assignment_groups/:assignment_group_id/assignments`

use std::collections::HashMap;
use std::sync::OnceLock;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use canvas_core::id::GlobalId;
use canvas_db::serializer_assignment_rows as adb;
use canvas_flags::Env;
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Facts;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::Policy;
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentSubmission, AssignmentView};
use canvas_serializers::assignment_group::AssignmentGroupArgs;
use canvas_serializers::Unported;
use serde_json::{Value, json};

use super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, ruby_array, unauthorized, view,
};
use super::ported;
use crate::api::{self, Call, Fallback, Page, Params};
use crate::policy_flags::PolicyFlags;
use crate::{AppState, Source};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/courses/{course_id}/assignment_groups",
            ported(get(assignment_groups_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments",
            ported(get(assignments_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignment_groups/{assignment_group_id}/assignments",
            ported(get(group_assignments_index)),
        )
}

async fn assignment_groups_index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| assignment_groups_action(call, course, lang)).await
}

async fn assignments_index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| assignments_action(call, course, None, lang)).await
}

async fn group_assignments_index(
    State(app): State<AppState>,
    Path((course, group)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| assignments_action(call, course, Some(group), lang)).await
}

/// Policy loader with coursework facts (`load_groups` + `coursework_facts::load`).
struct CwPerm<'a> {
    facts: Facts,
    flags: PolicyFlags<'a>,
    env: Env<'a>,
    now: chrono::NaiveDateTime,
}

impl<'a> CwPerm<'a> {
    async fn load(call: &'a Call, scope: &GroupScope, cw: &CourseworkScope) -> Result<CwPerm<'a>, Fallback> {
        let app = &call.ctx.app;
        let pool = app.db.default_pool();
        let site_admin = canvas_db::accounts::special(pool, "site_admin")
            .await?
            .ok_or(Fallback("no site admin"))?
            .id;
        let mut scope = scope.clone();
        scope
            .accounts
            .extend([AccountId(site_admin), AccountId(call.ctx.domain_root_account.id)]);
        let mut facts = load_groups(pool, &scope).await?;
        coursework_facts::load(pool, &mut facts, cw).await?;
        Ok(CwPerm {
            facts,
            flags: PolicyFlags::new(&app.flags),
            env: Env {
                pool,
                registry: &app.flags,
                site_admin_id: Some(site_admin),
                domain_root_account_id: Some(call.ctx.domain_root_account.id),
                local: app.test_mode,
            },
            now: call.ctx.clock.now_naive(),
        })
    }

    async fn ask<T>(&mut self, mut ask: impl FnMut(&Policy) -> T) -> Result<T, Fallback> {
        let (facts, now) = (&self.facts, self.now);
        Ok(self
            .flags
            .settle(&self.env, |features| ask(&Policy::new(facts, features, now)))
            .await?)
    }
}

/// First `jwt_encryption_keys` entry from `config/security.yml`.
fn jwt_encryption_key() -> Result<&'static str, Fallback> {
    static KEY: OnceLock<Option<String>> = OnceLock::new();
    let opt = KEY.get_or_init(|| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        let path = std::path::Path::new(&root).join("config/security.yml");
        let text = std::fs::read_to_string(path).ok()?;
        let mut in_keys = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("jwt_encryption_keys:") {
                in_keys = true;
                continue;
            }
            if in_keys {
                if let Some(rest) = trimmed.strip_prefix("- ") {
                    let k = rest.trim().trim_matches('\'').trim_matches('"');
                    if k.len() == 64 {
                        return Some(k.to_string());
                    }
                } else if !trimmed.is_empty() && !trimmed.starts_with('#') {
                    in_keys = false;
                }
            }
        }
        None
    });
    opt.as_deref().ok_or(Fallback("jwt_encryption_key missing"))
}

fn encryption_key(call: &Call) -> Result<&str, Fallback> {
    call.ctx
        .app
        .encryption_keys
        .first()
        .map(String::as_str)
        .ok_or(Fallback("encryption_key missing"))
}

fn parse_assignment_ids(params: &Params) -> Result<Option<Vec<i64>>, Fallback> {
    let raw_list = if !params.list("assignment_ids").is_empty() {
        params
            .list("assignment_ids")
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    } else if let Some(s) = params.get("assignment_ids") {
        if s.is_empty() {
            return Ok(None);
        }
        s.split(',').map(str::to_string).collect()
    } else {
        return Ok(None);
    };
    if raw_list.is_empty() {
        return Ok(None);
    }
    let mut ids = Vec::with_capacity(raw_list.len());
    for raw in raw_list {
        let id = GlobalId::parse(&raw).ok_or(Fallback("non-numeric assignment_ids"))?;
        if id.shard() != 0 {
            return Err(Fallback("cross-shard assignment_ids"));
        }
        ids.push(id.0);
    }
    Ok(Some(ids))
}

fn is_new_quizzes_ungraded_survey(settings: Option<&str>) -> bool {
    let Some(raw) = settings else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    v.get("new_quizzes")
        .and_then(|nq| nq.get("type"))
        .and_then(|t| t.as_str())
        == Some("ungraded_survey")
}

fn has_str(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

async fn assignment_groups_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    let params = &call.params;
    if params.get("grading_period_id").is_some_and(|g| !g.is_empty() && g != "0") {
        return Err(Fallback("assignment_groups grading_period_id"));
    }
    if params.boolean("scope_assignments_to_student") {
        return Err(Fallback("assignment_groups scope_assignments_to_student"));
    }
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (allowed, can_manage_asgs, can_read_all_asgs, can_include_vis, is_student, can_manage_grades) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, me.map(UserId), r);
            let gran = can("manage_assignments_add")
                || can("manage_assignments_edit")
                || can("manage_assignments_delete");
            let allowed = can("read")
                || can("view_all_grades")
                || can("manage_grades")
                || can("manage_assignments_add")
                || can("manage_assignments_edit");
            let read_all = can("manage_grades") || can("read_as_admin") || gran;
            let inc_vis = can("read_as_admin") || can("manage_grades") || gran;
            let student = me.is_some() && can("participate_as_student");
            (allowed, gran, read_all, inc_vis, student, can("manage_grades"))
        })
        .await?;
    if !allowed {
        let mut res = unauthorized(&call);
        // `assignment_groups#index` skips `require_user` and hits `render_unauthorized_action`,
        // which calls `set_no_cache_headers` (`Cache-Control: no-store`, `Pragma: no-cache`) even on 401.
        let h = res.headers_mut();
        h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
        return Ok(res);
    }

    let all_group_ids = adb::course_active_assignment_group_ids(pool, course.id).await?;
    let page = Page::from_params(params, all_group_ids.len()).ok_or(Fallback("assignment_groups invalid page"))?;
    let page_groups = page.slice(&all_group_ids);
    let base_url = format!("{}/api/v1/courses/{raw}/assignment_groups", call.origin);
    let link = page.link_header(&base_url, params);

    let includes = ruby_array(params, "include").unwrap_or_default();
    let excludes = ruby_array(params, "exclude_response_fields").unwrap_or_default();
    let override_dates = if params.has("override_assignment_dates") {
        params.boolean("override_assignment_dates")
    } else {
        true
    };
    let hide_zero_point_quizzes = params.boolean("hide_zero_point_quizzes");
    let exclude_types = ruby_array(params, "exclude_assignment_submission_types").unwrap_or_default();
    let filter_asg_ids = parse_assignment_ids(params)?;

    let include_assignments = has_str(&includes, "assignments");
    let include_submission = include_assignments && has_str(&includes, "submission");
    let observed_users = include_submission && has_str(&includes, "observed_users");
    if observed_users && me.is_none() {
        return Err(Fallback("observed_users without current_user"));
    }
    // Note: in `AssignmentGroupsController#index_groups_json`, `overwritten_includes`
    // is copied before `assignment_visibilities` deletes `"assignment_visibility"` from
    // `params[:include]`. When `can_include_vis` is true, visible-to-everyone assignments
    // get `[]`; when false, `assignment_json` falls back to `students_with_visibility`.
    let include_visibility = include_assignments && has_str(&includes, "assignment_visibility");

    // Select candidate assignments belonging to `page_groups`.
    let mut candidate_asgs: Vec<adb::CourseAssignmentRef> = if include_assignments && !page_groups.is_empty() {
        let mut list = adb::course_active_assignments(pool, course.id).await?;
        list.retain(|a| {
            let in_group = a.assignment_group_id.is_some_and(|gid| page_groups.contains(&gid));
            if !in_group {
                return false;
            }
            if is_new_quizzes_ungraded_survey(a.settings.as_deref()) {
                return false;
            }
            if hide_zero_point_quizzes && a.hide_in_gradebook {
                return false;
            }
            if !exclude_types.is_empty() {
                if let Some(st) = a.submission_types.as_deref() {
                    if matches!(st, "online_quiz" | "discussion_topic" | "wiki_page" | "external_tool")
                        && exclude_types.iter().any(|x| x == st)
                    {
                        return false;
                    }
                }
            }
            if let Some(ref ids) = filter_asg_ids {
                if !ids.contains(&a.id) {
                    return false;
                }
            }
            if !can_read_all_asgs && a.workflow_state != "published" {
                return false;
            }
            true
        });
        // Match `Course#active_assignments` default order: `assignments.title, assignments.position`.
        list.sort_by(|a, b| {
            a.title
                .as_deref()
                .unwrap_or("")
                .cmp(b.title.as_deref().unwrap_or(""))
                .then_with(|| a.position.unwrap_or(i32::MAX).cmp(&b.position.unwrap_or(i32::MAX)))
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    } else {
        vec![]
    };

    // Preload submissions if `include[]=submission`.
    let mut subs_by_asg: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut sub_ids_to_load: Vec<i64> = Vec::new();
    if include_submission && !candidate_asgs.is_empty() {
        if let Some(uid) = me {
            let mut sub_users = vec![uid];
            if observed_users {
                sub_users.extend(adb::observed_student_ids(pool, course.id, uid).await?);
                sub_users.sort();
                sub_users.dedup();
            }
            let cand_ids: Vec<i64> = candidate_asgs.iter().map(|a| a.id).collect();
            let subs = adb::submissions_for_assignments_and_users(pool, course.id, &cand_ids, &sub_users).await?;
            for s in subs {
                sub_ids_to_load.push(s.id);
                subs_by_asg.entry(s.assignment_id).or_default().push(s.id);
            }
        }
    }

    let cand_ids: Vec<i64> = candidate_asgs.iter().map(|a| a.id).collect();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: cand_ids,
        assignment_groups: page_groups.to_vec(),
        submissions: sub_ids_to_load,
        viewer: me,
        include_needs_grading: include_assignments && can_manage_grades && !has_str(&excludes, "needs_grading_count"),
        include_visibility,
        include_score_statistics: include_assignments && has_str(&includes, "score_statistics"),
        include_peer_review: include_assignments && has_str(&includes, "peer_review"),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;

    // Check master course restrictions (fallback if master/child course and admin).
    if !candidate_asgs.is_empty() && can_manage_asgs {
        if let Some(ce) = rows.course_extras.get(&course.id) {
            if ce.is_master_course || ce.is_child_course {
                return Err(Fallback("assignment_groups master_course_status"));
            }
        }
    }

    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;
    let stringify_ids = call.enc.string_ids;

    let body = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };

            // Filter by differentiated-assignment visibility for enrolled non-admin users.
            // `DifferentiableAssignment.teacher_or_public_user?` returns true when `!context.includes_user?(user)`.
            let enrolled_in_course = me.is_some_and(|uid| {
                p.facts.coursework.cw_enrollments.iter().any(|e| {
                    e.course_id == CourseId(course.id)
                        && e.user_id == UserId(uid)
                        && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
                })
            });
            let visible_asgs: Vec<&adb::CourseAssignmentRef> = if !can_read_all_asgs && enrolled_in_course {
                candidate_asgs
                    .iter()
                    .filter(|a| {
                        p.facts
                            .coursework
                            .assignments
                            .get(&a.id)
                            .is_some()
                            && av.assignment_visible_to_user(&rows.assignments[&a.id], me)
                    })
                    .collect()
            } else {
                candidate_asgs.iter().collect()
            };

            let can_assessment_reqs = is_student
                && p.feature_enabled(AccountId(course.account_id), "assignments_2_student")
                && has_str(&includes, "assessment_requests");
            let mut eff_includes = includes.clone();
            if !can_assessment_reqs {
                eff_includes.retain(|i| i != "assessment_requests");
            }

            let mut out = Vec::with_capacity(page_groups.len());
            for &gid in page_groups {
                let grp_asgs: Vec<i64> = visible_asgs
                    .iter()
                    .filter(|a| a.assignment_group_id == Some(gid))
                    .map(|a| a.id)
                    .collect();
                let gj = av.assignment_group_json(&AssignmentGroupArgs {
                    group: gid,
                    includes: &eff_includes,
                    override_assignment_dates: override_dates,
                    exclude_response_fields: &excludes,
                    stringify_json_ids: stringify_ids,
                    assignments: &grp_asgs,
                    include_overrides: has_str(&eff_includes, "overrides"),
                    include_score_statistics: has_str(&eff_includes, "score_statistics"),
                    include_assessment_requests: can_assessment_reqs,
                    master_course_status: None,
                    submissions: include_submission.then_some(&subs_by_asg),
                    observed_users,
                    empty_visibility_when_everyone: can_include_vis,
                })?;
                out.push(Value::Object(gj));
            }
            Ok::<Vec<Value>, Unported>(out)
        })
        .await??;

    // Suppress unused_mut warning cleanly.
    let _ = &mut candidate_asgs;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

async fn assignments_action(
    call: Call,
    raw: String,
    raw_group: Option<String>,
    lang: Option<String>,
) -> Outcome {
    let params = &call.params;
    if params.get("search_term").is_some_and(|t| !t.is_empty()) {
        return Err(Fallback("assignments_api search_term"));
    }
    if params.has("bucket") {
        return Err(Fallback("assignments_api bucket"));
    }
    if params.has("new_quizzes") {
        return Err(Fallback("assignments_api new_quizzes"));
    }
    if params.get("order_by").is_some_and(|o| !o.is_empty() && o != "position") {
        return Err(Fallback("assignments_api order_by"));
    }
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    // `log_api_asset_access` writes `asset_user_accesses` on token requests.
    let token = call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, Source::Token(_)));
    if token {
        return Err(Fallback("log_api_asset_access on a token request"));
    }

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (allowed, read_as_admin, can_manage_asgs, can_include_vis, can_manage_grades) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, me.map(UserId), r);
            let gran = can("manage_assignments_add")
                || can("manage_assignments_edit")
                || can("manage_assignments_delete");
            (
                can("read"),
                can("read_as_admin"),
                gran,
                can("read_as_admin") || can("manage_grades") || gran,
                can("manage_grades"),
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let group_id_filter: Option<i64> = match raw_group.as_deref().or_else(|| params.get("assignment_group_id")) {
        Some(g) if !g.is_empty() => {
            let gid = GlobalId::parse(g).ok_or(Fallback("non-numeric assignment_group_id"))?;
            if gid.shard() != 0 {
                return Err(Fallback("cross-shard assignment_group_id"));
            }
            Some(gid.0)
        }
        _ => None,
    };

    let raw_asg_ids = ruby_array(params, "assignment_ids");
    let filter_asg_ids = parse_assignment_ids(params)?;
    if let Some(ref ids) = filter_asg_ids {
        if ids.len() > 100 {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Request contains too many assignment_ids.  Limit 100" }),
            ));
        }
    }

    let can_see_unpublished = read_as_admin || can_manage_asgs;
    let mut list = adb::course_active_assignments(pool, course.id).await?;
    list.retain(|a| {
        if !can_see_unpublished && a.workflow_state != "published" {
            return false;
        }
        if params.has("post_to_sis") && a.post_to_sis != params.boolean("post_to_sis") {
            return false;
        }
        if params.boolean("exclude_checkpoints") && a.has_sub_assignments {
            return false;
        }
        if let Some(gid) = group_id_filter {
            if a.assignment_group_id != Some(gid) {
                return false;
            }
        }
        if let Some(ref ids) = filter_asg_ids {
            if !ids.contains(&a.id) {
                return false;
            }
        }
        true
    });
    // Order: `assignment_groups.position, assignments.position, assignments.id`
    list.sort_by_key(|a| (a.group_position.unwrap_or(i32::MAX), a.position.unwrap_or(i32::MAX), a.id));

    // Filter visibility for non-admins before pagination (matching `DifferentiableAssignment.scope_filter`).
    let all_ids: Vec<i64> = list.iter().map(|a| a.id).collect();
    let visible_ids: Vec<i64> = if !can_see_unpublished && !all_ids.is_empty() {
        let vis_need = AssignmentNeed {
            course: Some(course.id),
            assignments: all_ids.clone(),
            viewer: me,
            ..AssignmentNeed::default()
        };
        let vis_rows = AssignmentRows::load(pool, &vis_need, call.ctx.domain_root_account.id, now).await?;
        let (gs, cw) = vis_rows.policy_scopes(me, call.ctx.domain_root_account.id);
        let mut vp = CwPerm::load(&call, &gs, &cw).await?;
        let ek = encryption_key(&call)?.to_string();
        let jk = jwt_encryption_key()?;
        vp.ask(|p| {
            let enrolled_in_course = me.is_some_and(|uid| {
                p.facts.coursework.cw_enrollments.iter().any(|e| {
                    e.course_id == CourseId(course.id)
                        && e.user_id == UserId(uid)
                        && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
                })
            });
            if !enrolled_in_course {
                return all_ids.clone();
            }
            let v = view(&call, p, &vis_rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &vis_rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            all_ids
                .iter()
                .copied()
                .filter(|id| av.assignment_visible_to_user(&vis_rows.assignments[id], me))
                .collect()
        })
        .await?
    } else {
        all_ids
    };

    let page = Page::from_params(params, visible_ids.len()).ok_or(Fallback("assignments_api invalid page"))?;
    let page_asgs = page.slice(&visible_ids);
    let base_url = match group_id_filter {
        Some(gid) => format!("{}/api/v1/courses/{raw}/assignment_groups/{gid}/assignments", call.origin),
        None => format!("{}/api/v1/courses/{raw}/assignments", call.origin),
    };
    let link = page.link_header(&base_url, params);

    if let Some(ref raw_ids) = raw_asg_ids {
        if page_asgs.len() != raw_ids.len() {
            let present: Vec<String> = page_asgs.iter().map(|id| id.to_string()).collect();
            let invalid: Vec<&str> = raw_ids
                .iter()
                .map(String::as_str)
                .filter(|id| !present.iter().any(|p| p == id))
                .collect();
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "message": format!("Invalid assignment_ids: {}", invalid.join(",")) }),
            ));
        }
    }

    let includes = ruby_array(params, "include").unwrap_or_default();
    let include_submission = has_str(&includes, "submission");
    let observed_users = include_submission && has_str(&includes, "observed_users");
    let override_dates = if params.has("override_assignment_dates") {
        params.boolean("override_assignment_dates")
    } else {
        true
    };
    let needs_grading_by_section = params.boolean("needs_grading_count_by_section");
    let include_all_dates = has_str(&includes, "all_dates");
    let include_overrides = has_str(&includes, "overrides") && can_manage_asgs;
    let include_visibility = has_str(&includes, "assignment_visibility") && can_include_vis;

    let mut subs_by_asg: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut sub_ids_to_load: Vec<i64> = Vec::new();
    if include_submission && !page_asgs.is_empty() {
        if let Some(uid) = me {
            let mut sub_users = vec![uid];
            if observed_users {
                sub_users.extend(adb::observed_student_ids(pool, course.id, uid).await?);
                sub_users.sort();
                sub_users.dedup();
            }
            let subs = adb::submissions_for_assignments_and_users(pool, course.id, page_asgs, &sub_users).await?;
            for s in subs {
                sub_ids_to_load.push(s.id);
                subs_by_asg.entry(s.assignment_id).or_default().push(s.id);
            }
        }
    }

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: page_asgs.to_vec(),
        submissions: sub_ids_to_load,
        viewer: me,
        include_needs_grading: can_manage_grades,
        include_needs_grading_by_section: can_manage_grades && needs_grading_by_section,
        include_visibility,
        include_score_statistics: has_str(&includes, "score_statistics"),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;

    if read_as_admin {
        if let Some(ce) = rows.course_extras.get(&course.id) {
            if ce.is_master_course || ce.is_child_course {
                return Err(Fallback("assignments_api master_course_status"));
            }
        }
    }

    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let body = perm
        .ask(|p| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let mut out = Vec::with_capacity(page_asgs.len());
            for &aid in page_asgs {
                let sub = if include_submission {
                    if observed_users {
                        let slice = subs_by_asg.get(&aid).map(Vec::as_slice).unwrap_or(&[]);
                        Some(AssignmentSubmission::Many(slice))
                    } else {
                        subs_by_asg
                            .get(&aid)
                            .and_then(|v| v.first().copied())
                            .map(AssignmentSubmission::One)
                    }
                } else {
                    None
                };
                let aj = av.assignment_json(&AssignmentArgs {
                    assignment: aid,
                    include_discussion_topic: true,
                    include_all_dates,
                    override_dates,
                    needs_grading_count_by_section: needs_grading_by_section,
                    include_can_edit: has_str(&includes, "can_edit"),
                    include_visibility,
                    include_score_statistics: has_str(&includes, "score_statistics"),
                    include_overrides,
                    include_ab_guid: has_str(&includes, "ab_guid"),
                    include_checkpoints: has_str(&includes, "checkpoints"),
                    submission: sub,
                    submission_includes: &includes,
                    ..AssignmentArgs::default()
                })?;
                out.push(Value::Object(aj));
            }
            Ok::<Vec<Value>, Unported>(out)
        })
        .await??;

    Ok(api::with_link(call.json(Value::Array(body)), &link))
}
