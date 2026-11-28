//! `GradeChangeAuditApiController`:
//! All 12 routes under `/api/v1/audit/grade_change*`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use axum::http::StatusCode;
use canvas_db::audit_rows::{
    self, AssignmentCond, AuditAssignment, AuditCourse, BookmarkCursor, GradeChangeEventRow,
    GradeChangeFilter,
};
use canvas_db::feature_flags::ContextRef;
use canvas_db::serializer_rows::{self as sdb, Visibility};
use canvas_flags::{Env, Target};
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::Policy;
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows, Unported, time};
use serde_json::{Map, Value, json};

use crate::policy_flags::PolicyFlags;

use super::auth::find_active_user;
use super::bookmark::{self, SimplePage, parse_query_time};
use super::course::find_course;
use super::linked::{
    ApiId, apply_test_mode_utc_default, check_request_env, opt_bool, opt_f64, opt_i64, opt_str,
    page_view_json, parse_api_id, parse_ar_find_id,
};
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::courses::{Outcome, Perm, require_user, ruby_array, unauthorized, view};

pub async fn for_course(call: Call, raw_course_id: String, lang: Option<String>) -> Outcome {
    check_request_env(&call, lang.as_deref(), true).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(course) = find_course(&call, &raw_course_id, None).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if !course_authorized(&call, course.id).await? {
        return Ok(call.error(ApiError::NotFound));
    }
    let filter = GradeChangeFilter {
        course_id: Some(course.id),
        ..Default::default()
    };
    let path = format!("/api/v1/audit/grade_change/courses/{}", course.id);
    render_events(&call, &filter, &path, Some(&course), false).await
}

pub async fn for_assignment(
    call: Call,
    raw_assignment_id: String,
    lang: Option<String>,
) -> Outcome {
    check_request_env(&call, lang.as_deref(), true).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let Some(assignment) = find_assignment(&call, &raw_assignment_id, None, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if assignment.context_type != "Course" {
        return Err(Fallback("non-course assignment grade change audit"));
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = audit_rows::find_course_by_id(pool, assignment.context_id, None).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    if course.root_account_id != call.ctx.domain_root_account.id
        || !course_authorized(&call, course.id).await?
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let filter = GradeChangeFilter {
        assignment: AssignmentCond::Ids(vec![assignment.id]),
        ..Default::default()
    };
    let path = format!("/api/v1/audit/grade_change/assignments/{}", assignment.id);
    render_events(&call, &filter, &path, None, false).await
}

pub async fn for_student(call: Call, raw_student_id: String, lang: Option<String>) -> Outcome {
    check_request_env(&call, lang.as_deref(), true).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if !admin_authorized(&call).await? {
        return Ok(unauthorized(&call));
    }
    let Some(student_id) = find_active_user(&call, &raw_student_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    if !audit_rows::account_has_associated_user(pool, call.ctx.domain_root_account.id, student_id)
        .await?
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let filter = GradeChangeFilter {
        root_account_id: Some(call.ctx.domain_root_account.id),
        student_id: Some(student_id),
        ..Default::default()
    };
    let path = format!("/api/v1/audit/grade_change/students/{student_id}");
    render_events(&call, &filter, &path, None, true).await
}

pub async fn for_grader(call: Call, raw_grader_id: String, lang: Option<String>) -> Outcome {
    check_request_env(&call, lang.as_deref(), true).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    if !admin_authorized(&call).await? {
        return Ok(unauthorized(&call));
    }
    let Some(grader_id) = find_active_user(&call, &raw_grader_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    if !audit_rows::account_has_associated_user(pool, call.ctx.domain_root_account.id, grader_id)
        .await?
    {
        return Ok(call.error(ApiError::NotFound));
    }
    let filter = GradeChangeFilter {
        root_account_id: Some(call.ctx.domain_root_account.id),
        grader_id: Some(grader_id),
        ..Default::default()
    };
    let path = format!("/api/v1/audit/grade_change/graders/{grader_id}");
    render_events(&call, &filter, &path, None, false).await
}

#[derive(Default)]
pub struct CourseOtherParams {
    pub course_id: String,
    pub assignment_id: Option<String>,
    pub grader_id: Option<String>,
    pub student_id: Option<String>,
}

pub async fn for_course_and_other(
    call: Call,
    p: CourseOtherParams,
    lang: Option<String>,
) -> Outcome {
    check_request_env(&call, lang.as_deref(), true).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = find_course(&call, &p.course_id, None).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if !course_authorized(&call, course.id).await? {
        return Ok(call.error(ApiError::NotFound));
    }

    let restrict_override = p.assignment_id.as_deref() == Some("override");
    let assignment = if restrict_override {
        None
    } else if let Some(raw_a) = &p.assignment_id {
        let Some(a) = find_assignment(&call, raw_a, Some(course.id), false).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        Some(a)
    } else {
        None
    };

    let grader_id = if let Some(raw_g) = &p.grader_id {
        let Some(gid) = parse_ar_find_id(raw_g)? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if !audit_rows::course_has_user(pool, course.id, gid).await? {
            return Ok(call.error(ApiError::NotFound));
        }
        Some(gid)
    } else {
        None
    };

    let student_id = if let Some(raw_s) = &p.student_id {
        let Some(sid) = parse_ar_find_id(raw_s)? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if !audit_rows::course_has_user(pool, course.id, sid).await? {
            return Ok(call.error(ApiError::NotFound));
        }
        Some(sid)
    } else {
        None
    };

    let assignment_cond = if restrict_override {
        AssignmentCond::OverrideNull
    } else if let Some(a) = &assignment {
        if a.has_sub_assignments && course_feature_enabled(&call, course.id, "discussion_checkpoints").await? {
            let mut ids = vec![a.id];
            ids.extend(audit_rows::sub_assignment_ids(pool, a.id).await?);
            AssignmentCond::Ids(ids)
        } else {
            AssignmentCond::Ids(vec![a.id])
        }
    } else {
        AssignmentCond::Any
    };

    let filter = GradeChangeFilter {
        course_id: Some(course.id),
        root_account_id: None,
        assignment: assignment_cond,
        student_id,
        grader_id,
    };

    // `send(url_method, route_args)` fills path segments from `request.path_parameters`
    // and serializes `route_args` (`assignment`, `course`, `grader`, `student`, without `_id`)
    // as sorted query params on the Link base URL.
    let mut path = format!("/api/v1/audit/grade_change/courses/{}", p.course_id);
    if let Some(raw_a) = &p.assignment_id {
        path.push_str(&format!("/assignments/{raw_a}"));
    }
    if let Some(raw_g) = &p.grader_id {
        path.push_str(&format!("/graders/{raw_g}"));
    }
    if let Some(raw_s) = &p.student_id {
        path.push_str(&format!("/students/{raw_s}"));
    }
    let mut route_q = Vec::new();
    if restrict_override {
        route_q.push("assignment=override".to_string());
    } else if let Some(a) = &assignment {
        route_q.push(format!("assignment={}", a.id));
    }
    route_q.push(format!("course={}", course.id));
    if let Some(g) = grader_id {
        route_q.push(format!("grader={g}"));
    }
    if let Some(s) = student_id {
        route_q.push(format!("student={s}"));
    }
    path.push('?');
    path.push_str(&route_q.join("&"));

    let remove_anonymous = p.student_id.as_deref().is_some_and(|s| !s.is_empty());
    render_events(&call, &filter, &path, Some(&course), remove_anonymous).await
}

pub async fn query(call: Call, lang: Option<String>) -> Outcome {
    check_request_env(&call, lang.as_deref(), true).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let p_course = non_empty(call.params.get("course_id"));
    let p_assignment = non_empty(call.params.get("assignment_id"));
    let p_student = non_empty(call.params.get("student_id"));
    let p_grader = non_empty(call.params.get("grader_id"));

    let override_mode = p_assignment == Some("override");

    let (course, assignment, student_id, grader_id) = if let Some(raw_c) = p_course {
        let Some(course) = find_course(&call, raw_c, None).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if !course_authorized(&call, course.id).await? {
            return Ok(call.error(ApiError::NotFound));
        }
        let student = match p_student {
            Some(raw_s) => match find_course_user(&call, course.id, raw_s).await? {
                Some(id) => Some(id),
                None => return Ok(call.error(ApiError::NotFound)),
            },
            None => None,
        };
        let grader = match p_grader {
            Some(raw_g) => match find_active_user(&call, raw_g).await? {
                Some(id) => Some(id),
                None => return Ok(call.error(ApiError::NotFound)),
            },
            None => None,
        };
        let assignment = if override_mode {
            None
        } else if let Some(raw_a) = p_assignment {
            match find_assignment(&call, raw_a, Some(course.id), false).await? {
                Some(a) => Some(a),
                None => return Ok(call.error(ApiError::NotFound)),
            }
        } else {
            None
        };
        (Some(course), assignment, student, grader)
    } else if let Some(raw_a) = p_assignment {
        if override_mode {
            return Err(Fallback("grade_change query assignment_id=override without course_id"));
        }
        let Some(assignment) = find_assignment(&call, raw_a, None, true).await? else {
            return Ok(call.error(ApiError::NotFound));
        };
        if assignment.context_type != "Course" {
            return Err(Fallback("non-course assignment grade change query"));
        }
        let Some(course) = audit_rows::find_course_by_id(pool, assignment.context_id, None).await?
        else {
            return Ok(call.error(ApiError::NotFound));
        };
        if !course_authorized(&call, course.id).await? {
            return Ok(call.error(ApiError::NotFound));
        }
        let student = match p_student {
            Some(raw_s) => match find_course_user(&call, course.id, raw_s).await? {
                Some(id) => Some(id),
                None => return Ok(call.error(ApiError::NotFound)),
            },
            None => None,
        };
        let grader = match p_grader {
            Some(raw_g) => match find_active_user(&call, raw_g).await? {
                Some(id) => Some(id),
                None => return Ok(call.error(ApiError::NotFound)),
            },
            None => None,
        };
        (Some(course), Some(assignment), student, grader)
    } else {
        if !admin_authorized(&call).await? {
            return Ok(unauthorized(&call));
        }
        let student = match p_student {
            Some(raw_s) => match find_active_user(&call, raw_s).await? {
                Some(id) => Some(id),
                None => return Ok(call.error(ApiError::NotFound)),
            },
            None => None,
        };
        let grader = match p_grader {
            Some(raw_g) => match find_active_user(&call, raw_g).await? {
                Some(id) => Some(id),
                None => return Ok(call.error(ApiError::NotFound)),
            },
            None => None,
        };
        (None, None, student, grader)
    };

    if course.is_none() && !override_mode && assignment.is_none() && student_id.is_none() && grader_id.is_none() {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({"message": "Must specify at least one query condition"}),
        )));
    }

    let assignment_cond = if override_mode {
        AssignmentCond::OverrideNull
    } else if let Some(a) = &assignment {
        AssignmentCond::Ids(vec![a.id])
    } else {
        AssignmentCond::Any
    };
    let filter = GradeChangeFilter {
        course_id: course.as_ref().map(|c| c.id),
        root_account_id: None,
        assignment: assignment_cond,
        student_id,
        grader_id,
    };
    render_events(
        &call,
        &filter,
        "/api/v1/audit/grade_change",
        course.as_ref(),
        p_student.is_some(),
    )
    .await
}

fn non_empty(v: Option<&str>) -> Option<&str> {
    v.filter(|s| !s.is_empty())
}

async fn admin_authorized(call: &Call) -> Result<bool, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let scope = GroupScope { users: me.into_iter().collect(), ..Default::default() };
    let mut perm = Perm::load(call, &scope).await?;
    perm.ask(|p| {
        p.grants(
            p.account(AccountId(call.ctx.domain_root_account.id)),
            me,
            "view_grade_changes",
        )
    })
    .await
}

async fn course_authorized(call: &Call, course_id: i64) -> Result<bool, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let scope = GroupScope {
        users: me.into_iter().collect(),
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    perm.ask(|p| {
        let c = &p.facts.courses[&CourseId(course_id)];
        p.grants(c, me, "manage_grades") || p.grants(c, me, "view_all_grades")
    })
    .await
}

async fn course_feature_enabled(call: &Call, course_id: i64, flag: &str) -> Result<bool, Fallback> {
    let app = &call.ctx.app;
    let pool = app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let env = Env {
        pool,
        registry: &app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let Some(target) = Target::load(&env, ContextRef::Course(course_id)).await? else {
        return Ok(false);
    };
    Ok(env.feature_enabled(&target, flag).await?)
}

async fn find_assignment(
    call: &Call,
    raw: &str,
    course_id: Option<i64>,
    active_only: bool,
) -> Result<Option<AuditAssignment>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match parse_api_id(raw)? {
        ApiId::Numeric(n) => {
            Ok(audit_rows::find_assignment_by_id(pool, n, course_id, active_only).await?)
        }
        ApiId::Invalid => Ok(None),
        ApiId::Sis { .. } | ApiId::Uuid(_) => Err(Fallback("assignment api_find by sis/uuid")),
    }
}

async fn find_course_user(call: &Call, course_id: i64, raw: &str) -> Result<Option<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    if raw == "self" {
        if let Some(l) = &call.ctx.login {
            return Ok(audit_rows::course_has_user(pool, course_id, l.user.id)
                .await?
                .then_some(l.user.id));
        }
    }
    match parse_api_id(raw)? {
        ApiId::Numeric(n) => Ok(audit_rows::course_has_user(pool, course_id, n)
            .await?
            .then_some(n)),
        ApiId::Invalid => Ok(None),
        ApiId::Sis { .. } | ApiId::Uuid(_) => Err(Fallback("course user api_find by sis/uuid")),
    }
}

async fn render_events(
    call: &Call,
    filter: &GradeChangeFilter,
    path: &str,
    course: Option<&AuditCourse>,
    remove_anonymous: bool,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let oldest = parse_query_time(&call.params, "start_time")?;
    let newest = parse_query_time(&call.params, "end_time")?;
    let page = match SimplePage::from_params(&call.params) {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };

    let include_overrides = match course {
        None => true,
        Some(c) => {
            let s = Settings::parse(c.settings.as_deref());
            s.str("allow_final_grade_override") == Some("true")
                && course_feature_enabled(call, c.id, "final_grades_override").await?
        }
    };

    // Paginate (with `BookmarkedCollection::FilterProxy` when overrides are excluded).
    let (mut events, next_page) = if include_overrides {
        let mut rows =
            audit_rows::grade_change_events(pool, filter, oldest, newest, page.cursor, page.per_page + 1)
                .await?;
        let has_more = rows.len() as i64 > page.per_page;
        rows.truncate(page.per_page as usize);
        let next = if has_more {
            rows.last().map(|r| SimplePage::next_page(r.created_at, r.id))
        } else {
            None
        };
        (rows, next)
    } else {
        paginate_excluding_overrides(pool, filter, oldest, newest, page.cursor, page.per_page)
            .await?
    };

    let link = bookmark::link_header(
        &call.origin,
        path,
        &call.params,
        page.per_page,
        &page.current_page,
        next_page.as_deref(),
    );

    // `include[]=current_grade`
    let includes = ruby_array(&call.params, "include").unwrap_or_default();
    let include_current_grade = includes.iter().any(|i| i == "current_grade");
    let mut current_grades: Vec<Option<String>> = vec![None; events.len()];
    if include_current_grade && !events.is_empty() {
        let sub_ids: Vec<i64> = events.iter().filter_map(|e| e.submission_id).collect();
        let sub_map: HashMap<i64, Option<String>> =
            audit_rows::submission_grades(pool, &sub_ids).await?.into_iter().collect();

        let mut course_pairs = Vec::new();
        let mut gp_triples = Vec::new();
        for (i, e) in events.iter().enumerate() {
            if let Some(sid) = e.submission_id {
                current_grades[i] = match sub_map.get(&sid) {
                    Some(g) => g.clone(),
                    None => Some("N/A".to_string()),
                };
            } else if let Some(gp) = e.grading_period_id {
                gp_triples.push((e.context_id, e.student_id, gp));
            } else {
                course_pairs.push((e.context_id, e.student_id));
            }
        }

        if !course_pairs.is_empty() || !gp_triples.is_empty() {
            let scores = audit_rows::override_scores(pool, &course_pairs, &gp_triples).await?;
            let mut score_map: HashMap<(i64, i64, Option<i64>), Option<f64>> = HashMap::new();
            for s in scores {
                score_map.insert((s.course_id, s.user_id, s.grading_period_id), s.override_score);
            }
            let override_course_ids: Vec<i64> = events
                .iter()
                .filter(|e| e.submission_id.is_none())
                .map(|e| e.context_id)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let mut course_scheme: HashMap<i64, (bool, Option<i64>)> = HashMap::new();
            for cid in override_course_ids {
                if let Some(c) = audit_rows::find_course_by_id(pool, cid, None).await? {
                    let s = Settings::parse(c.settings.as_deref());
                    let enabled = s.truthy("grading_standard_enabled") || c.grading_standard_id.is_some();
                    course_scheme.insert(cid, (enabled, c.grading_standard_id));
                }
            }
            for (i, e) in events.iter().enumerate() {
                if e.submission_id.is_some() {
                    continue;
                }
                let key = (e.context_id, e.student_id, e.grading_period_id);
                let Some(Some(score)) = score_map.get(&key) else {
                    current_grades[i] = None;
                    continue;
                };
                if let Some(&(enabled, std_id)) = course_scheme.get(&e.context_id) {
                    if enabled {
                        // `grading_standard_enabled = true` stores id 0: the default standard
                        if let Some(sid) = std_id.filter(|&sid| sid != 0) {
                            // `grading_standard_or_default.score_to_grade(score)`
                            let gs = canvas_db::gradebook_rows::find_grading_standard(pool, sid)
                                .await?
                                .and_then(|g| {
                                    canvas_db::submissions_grading::GradingStandardData::from_yaml(
                                        g.data.as_deref(),
                                        g.version,
                                        g.points_based,
                                        g.scaling_factor,
                                    )
                                })
                                .ok_or(Fallback("grade_change override grading_standard data"))?;
                            current_grades[i] = Some(gs.score_to_grade(*score));
                            continue;
                        }
                        current_grades[i] = Some(default_scheme_grade(*score).to_string());
                        continue;
                    }
                }
                current_grades[i] = Some(format_percentage(*score));
            }
        }
    }

    // `events_visible_to_current_user` when `course.present?`
    let mut paired: Vec<(GradeChangeEventRow, Option<String>)> =
        events.drain(..).zip(current_grades).collect();
    if let Some(c) = course {
        if !paired.is_empty() {
            let visible = visible_students_for_course(call, c.id).await?;
            paired.retain(|(e, _)| visible.contains(&e.student_id));
        }
    }

    // Anonymous & muted filtering / redaction
    let mut redacted_students: Vec<Option<i64>> = Vec::with_capacity(paired.len());
    if !paired.is_empty() {
        let a_ids: Vec<i64> = paired
            .iter()
            .filter_map(|(e, _)| e.assignment_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let anon_muted: HashMap<i64, bool> = audit_rows::assignments_anon_muted(pool, &a_ids)
            .await?
            .into_iter()
            .map(|(id, anon, muted)| (id, anon && muted))
            .collect();
        if remove_anonymous {
            paired.retain(|(e, _)| {
                !e.assignment_id.is_some_and(|aid| anon_muted.get(&aid).copied().unwrap_or(false))
            });
            for (e, _) in &paired {
                redacted_students.push(Some(e.student_id));
            }
        } else {
            for (e, _) in &paired {
                let hide = e.assignment_id.is_some_and(|aid| anon_muted.get(&aid).copied().unwrap_or(false));
                redacted_students.push(if hide { None } else { Some(e.student_id) });
            }
        }
    }

    let assignment_ids: Vec<i64> = paired
        .iter()
        .filter_map(|(e, _)| e.assignment_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    // Render compound JSON (using shared `AssignmentView::assignments_json` when assignments are present).
    let pv4 = audit_rows::page_views_pv4(pool).await?;
    let course_ids: Vec<i64> = paired
        .iter()
        .filter(|(e, _)| e.context_type == "Course")
        .map(|(e, _)| e.context_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let existing_courses = audit_rows::existing_course_ids(pool, &course_ids).await?;

    let mut user_id_set = BTreeSet::new();
    for ((e, _), student) in paired.iter().zip(&redacted_students) {
        if let Some(g) = e.grader_id {
            user_id_set.insert(g);
        }
        if let Some(s) = *student {
            user_id_set.insert(s);
        }
    }
    let user_ids: Vec<i64> = user_id_set.into_iter().collect();
    let existing_users = audit_rows::existing_user_ids(pool, &user_ids).await?;

    let req_ids: Vec<String> = paired
        .iter()
        .map(|(e, _)| e.request_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let page_views = if pv4 {
        vec![]
    } else {
        audit_rows::page_views_by_request_ids(pool, &req_ids).await?
    };
    let pv_set: HashSet<&str> = page_views.iter().map(|pv| pv.request_id.as_str()).collect();

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let (assignments_json, courses_json, users_json) = if assignment_ids.is_empty() {
        let need = Need {
            users: existing_users.clone(),
            course_json: existing_courses.clone(),
            viewer: me,
            ..Need::default()
        };
        let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
        apply_test_mode_utc_default(&mut rows, call.ctx.app.test_mode);

        let scope = rows.policy_scope(me, call.ctx.domain_root_account.id);
        let mut perm = Perm::load(call, &scope).await?;
        let (courses_j, users_j) = perm
            .ask(|p| -> Result<(Vec<Value>, Vec<Value>), Unported> {
                let v = view(call, p, &rows);
                let courses: Vec<Value> = existing_courses
                    .iter()
                    .map(|&id| {
                        v.course_json(&CourseArgs {
                            course: id,
                            includes: &[],
                            enrollments: Some(&[]),
                            prefer_friendly_name: true,
                        })
                        .map(Value::Object)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let users: Vec<Value> = existing_users
                    .iter()
                    .map(|&id| {
                        v.user_json_in_account(id, call.ctx.domain_root_account.id, &[], &[])
                            .map(Value::Object)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((courses, users))
            })
            .await??;
        (vec![], courses_j, users_j)
    } else {
        let now = call.ctx.clock.now_naive();
        let aneed = AssignmentNeed {
            assignments: assignment_ids.clone(),
            users: existing_users.clone(),
            viewer: me,
            ..AssignmentNeed::default()
        };
        let mut arows =
            AssignmentRows::load(pool, &aneed, call.ctx.domain_root_account.id, now).await?;
        apply_test_mode_utc_default(&mut arows.base, call.ctx.app.test_mode);

        // If an override event references a course that has no assignment in `assignment_ids`,
        // its course details wouldn't be in `arows.base.course_details`.
        if existing_courses
            .iter()
            .any(|cid| !arows.base.course_details.contains_key(cid))
        {
            return Err(Fallback("grade_change mixed override and assignment courses"));
        }

        let existing_assignments: Vec<i64> = assignment_ids
            .iter()
            .copied()
            .filter(|id| arows.assignments.contains_key(id))
            .collect();

        let (gscope, cw_scope) = arows.policy_scopes(me, call.ctx.domain_root_account.id);
        let enc_key = call
            .ctx
            .app
            .encryption_keys
            .first()
            .map(String::as_str)
            .ok_or(Fallback("encryption_key missing"))?;
        let jwt_key = jwt_encryption_key()?;
        ask_with_coursework(call, &gscope, &cw_scope, |p| -> Result<(Vec<Value>, Vec<Value>, Vec<Value>), Unported> {
            let v = view(call, p, &arows.base);
            let av = AssignmentView {
                view: &v,
                rows: &arows,
                encryption_key: enc_key,
                jwt_key,
            };
            let mut asgs = av.assignments_json(&existing_assignments, &AssignmentArgs::default())?;
            // `Api::V1::Assignment#assignments_json`: when all assignments share one
            // context, Rails excludes `in_closed_grading_period` in `assignment_json`
            // and appends it at the end of each hash.
            let single_context = existing_assignments
                .iter()
                .filter_map(|id| arows.assignments.get(id))
                .map(|a| (a.context_id, a.context_type.as_str()))
                .collect::<BTreeSet<_>>()
                .len()
                == 1;
            if single_context {
                for item in &mut asgs {
                    if let Value::Object(map) = item {
                        if let Some(v) = map.shift_remove("in_closed_grading_period") {
                            map.insert("in_closed_grading_period".to_string(), v);
                        }
                    }
                }
            }
            let courses: Vec<Value> = existing_courses
                .iter()
                .map(|&id| {
                    v.course_json(&CourseArgs {
                        course: id,
                        includes: &[],
                        enrollments: Some(&[]),
                        prefer_friendly_name: true,
                    })
                    .map(Value::Object)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let users: Vec<Value> = existing_users
                .iter()
                .map(|&id| {
                    v.user_json_in_account(id, call.ctx.domain_root_account.id, &[], &[])
                        .map(Value::Object)
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok((asgs, courses, users))
        })
        .await??
    };

    let page_views_json: Vec<Value> = page_views.iter().map(page_view_json).collect();

    let events_json: Vec<Value> = paired
        .iter()
        .zip(&redacted_students)
        .map(|((e, grade_current), &student)| {
            let is_override = e.submission_id.is_none();
            let pv = pv_set.contains(e.request_id.as_str()).then_some(e.request_id.as_str());
            let mut links = Map::new();
            links.insert(
                "course".into(),
                opt_i64((e.context_type == "Course").then_some(e.context_id)),
            );
            links.insert(
                "student".into(),
                student.map_or(Value::Null, |s| Value::String(s.to_string())),
            );
            links.insert(
                "grader".into(),
                e.grader_id.map_or(Value::Null, |g| Value::String(g.to_string())),
            );
            links.insert("page_view".into(), opt_str(pv));
            if !is_override {
                links.insert("assignment".into(), opt_i64(e.assignment_id));
            }

            let mut m = Map::new();
            m.insert("id".into(), e.uuid.clone().into());
            m.insert("created_at".into(), time(Some(e.created_at)));
            m.insert("event_type".into(), e.event_type.clone().into());
            m.insert(
                "grade_before".into(),
                display_grade(is_override, e.grade_before.as_deref(), e.score_before),
            );
            m.insert(
                "grade_after".into(),
                display_grade(is_override, e.grade_after.as_deref(), e.score_after),
            );
            m.insert("excused_before".into(), e.excused_before.into());
            m.insert("excused_after".into(), e.excused_after.into());
            m.insert("graded_anonymously".into(), opt_bool(e.graded_anonymously));
            m.insert("points_possible_after".into(), opt_f64(e.points_possible_after));
            m.insert("points_possible_before".into(), opt_f64(e.points_possible_before));
            m.insert(
                "version_number".into(),
                opt_i64(e.submission_version_number.map(i64::from)),
            );
            m.insert("links".into(), Value::Object(links));
            if let Some(gc) = grade_current.as_deref().filter(|s| !s.is_empty()) {
                m.insert("grade_current".into(), Value::String(gc.to_string()));
            }
            if is_override {
                m.insert("course_override_grade".into(), true.into());
            }
            Value::Object(m)
        })
        .collect();

    let user_link = json!({ "href": null, "type": "user" });
    let body = json!({
        "links": {
            "events.assignment": format!("{}/api/v1/courses/{{events.course}}/assignments/{{events.assignment}}", call.origin),
            "events.course": format!("{}/api/v1/courses/{{events.course}}", call.origin),
            "events.student": user_link,
            "events.grader": user_link,
            "events.page_view": null,
        },
        "events": events_json,
        "linked": {
            "page_views": page_views_json,
            "assignments": assignments_json,
            "courses": courses_json,
            "users": users_json,
        }
    });
    Ok(api::with_link(call.json(body), &link))
}

/// Emulates `BookmarkedCollection::FilterProxy` rejecting `override_grade?`
/// (`submission_id IS NULL`) so `next_bookmark` matches Rails exactly.
async fn paginate_excluding_overrides(
    pool: &canvas_db::PgPool,
    filter: &GradeChangeFilter,
    oldest: Option<chrono::NaiveDateTime>,
    newest: Option<chrono::NaiveDateTime>,
    initial_cursor: Option<BookmarkCursor>,
    per_page: i64,
) -> Result<(Vec<GradeChangeEventRow>, Option<String>), canvas_db::Error> {
    let mut cursor = initial_cursor;
    let mut out = Vec::with_capacity(per_page as usize);
    let mut has_more = false;
    loop {
        let chunk_size = per_page + 1;
        let mut sub =
            audit_rows::grade_change_events(pool, filter, oldest, newest, cursor, chunk_size + 1)
                .await?;
        if sub.is_empty() {
            break;
        }
        let sub_has_more = sub.len() as i64 > chunk_size;
        sub.truncate(chunk_size as usize);
        let sub_next = sub_has_more.then(|| {
            let last = sub.last().unwrap();
            BookmarkCursor::TimeAndId {
                created_at: last.created_at,
                id: last.id,
                include: false,
            }
        });
        let mut idx = 0;
        while (out.len() as i64) < per_page && idx < sub.len() {
            let item = &sub[idx];
            idx += 1;
            if item.submission_id.is_some() {
                out.push(item.clone());
            }
        }
        let sub_remaining = idx < sub.len();
        has_more = sub_remaining || sub_has_more;
        if sub_next.is_none() || (out.len() as i64) >= per_page {
            break;
        }
        cursor = sub_next;
    }
    let next_page = if has_more {
        out.last().map(|r| SimplePage::next_page(r.created_at, r.id))
    } else {
        None
    };
    Ok((out, next_page))
}

async fn visible_students_for_course(
    call: &Call,
    course_id: i64,
) -> Result<HashSet<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let (read_roster, admin) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course_id)];
            let can = |r: &str| p.grants(c, me.map(UserId), r);
            let admin = [
                "read_as_admin",
                "view_all_grades",
                "manage_grades",
                "manage_students",
                "allow_course_admin_actions",
            ]
            .iter()
            .any(|r| can(r));
            (can("read_roster"), admin)
        })
        .await?;

    let mut vis = match me {
        Some(me) => sdb::visibilities(pool, course_id, me).await?,
        None => vec![],
    };
    vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let limited_to_sections = !vis.is_empty() && vis.iter().all(|v| v.1);
    let sections = || vis.iter().map(|v| v.0).collect::<Vec<_>>();
    let visibility = if !read_roster && !admin {
        Visibility::Restricted(vis.iter().filter_map(|v| v.3).chain(me).collect())
    } else if limited_to_sections {
        if admin {
            Visibility::Sections(sections())
        } else {
            Visibility::SectionsLimited(sections())
        }
    } else if admin {
        Visibility::Full
    } else {
        Visibility::Limited
    };
    let can_see_student_view = matches!(visibility, Visibility::Full)
        || vis.iter().any(|(_, _, kind, _, _, _)| {
            matches!(
                kind.as_str(),
                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment" | "StudentViewEnrollment"
            )
        });
    let ids =
        audit_rows::visible_student_ids(pool, course_id, &visibility, can_see_student_view).await?;
    Ok(ids.into_iter().collect())
}

fn display_grade(is_override: bool, grade: Option<&str>, score: Option<f64>) -> Value {
    if !is_override || grade.is_some_and(|g| !g.is_empty()) {
        return opt_str(grade);
    }
    match score {
        Some(s) => Value::String(format_percentage(s)),
        None => Value::Null,
    }
}

/// `I18n.n(score, percentage: true)` in English: strip trailing zeros, append `%`.
fn format_percentage(score: f64) -> String {
    let rounded = (score * 1000.0).round() / 1000.0;
    let s = format!("{rounded}");
    format!("{s}%")
}

/// `GradingStandard.default_grading_scheme` (`score` is 0..=100).
fn default_scheme_grade(score: f64) -> &'static str {
    const SCHEME: &[(&str, f64)] = &[
        ("A", 94.0),
        ("A-", 90.0),
        ("B+", 87.0),
        ("B", 84.0),
        ("B-", 80.0),
        ("C+", 77.0),
        ("C", 74.0),
        ("C-", 70.0),
        ("D+", 67.0),
        ("D", 64.0),
        ("D-", 61.0),
        ("F", 0.0),
    ];
    for &(letter, min) in SCHEME {
        if score >= min {
            return letter;
        }
    }
    "F"
}

async fn ask_with_coursework<T>(
    call: &Call,
    scope: &GroupScope,
    cw: &CourseworkScope,
    mut ask: impl FnMut(&Policy) -> T,
) -> Result<T, Fallback> {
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
    let mut flags = PolicyFlags::new(&app.flags);
    let env = Env {
        pool,
        registry: &app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: app.test_mode,
    };
    let now = call.ctx.clock.now_naive();
    Ok(flags
        .settle(&env, |features| ask(&Policy::new(&facts, features, now)))
        .await?)
}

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
