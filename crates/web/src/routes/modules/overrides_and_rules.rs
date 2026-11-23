//! `ModuleAssignmentOverridesController` (84 reqs) and
//! `ConditionalRelease::{RulesController, StatsController}` (56 reqs).

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::modules_rows::{self as mdb, uniq_i64};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::context_module::module_assignment_overrides_json;
use canvas_serializers::time;
use serde_json::{Map, Value, json};

use super::{
    ModPerm, Outcome, accept_language, bad_request_err, bad_request_msg, check_english,
    find_course, parse_id, require_user, ruby_array, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};

pub(crate) async fn overrides_index(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        overrides_index_action(call, course, module_id, lang)
    })
    .await
}

pub(crate) async fn overrides_bulk_update(
    State(app): State<AppState>,
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        overrides_bulk_update_action(call, course, module_id, lang)
    })
    .await
}

pub(crate) async fn convert_tag_overrides(
    State(app): State<AppState>,
    Path((_course, _module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, |_call| async {
        Err(Fallback("OverrideConverterService"))
    })
    .await
}

pub(crate) async fn rules_index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| rules_index_action(call, course, lang)).await
}

pub(crate) async fn rules_show(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| rules_show_action(call, course, id, lang)).await
}

pub(crate) async fn rules_create(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| rules_create_action(call, course, lang)).await
}

pub(crate) async fn rules_update(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| rules_update_action(call, course, id, lang)).await
}

pub(crate) async fn rules_destroy(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| rules_destroy_action(call, course, id, lang)).await
}

pub(crate) async fn stats_students_per_range(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        stats_guard(call, course, lang, false, "conditional_release stats_students_per_range")
    })
    .await
}

pub(crate) async fn stats_student_details(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        stats_guard(call, course, lang, true, "conditional_release stats_student_details")
    })
    .await
}

/// `ModuleAssignmentOverridesController#index` (65 reqs).
async fn overrides_index_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module, "non-numeric context_module_id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[module_id], &[]).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "manage_course_content_edit",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let mods = mdb::context_modules_by_ids(pool, &[module_id]).await?;
    let Some(cm) = mods
        .into_iter()
        .find(|m| m.context_id == course.id && m.context_type == "Course" && !m.deleted())
    else {
        return Ok(call.error(ApiError::NotFound));
    };

    let overrides = mdb::module_overrides_active(pool, cm.id).await?;
    let page = Page::from_params(&call.params, overrides.len())
        .ok_or(Fallback("module_assignment_overrides invalid page"))?;
    let page_ovs = page.slice(&overrides);
    let base_url = format!(
        "{}/api/v1/courses/{raw_course}/modules/{raw_module}/assignment_overrides",
        call.origin
    );
    let link = page.link_header(&base_url, &call.params);

    let adhoc_ids: Vec<i64> = page_ovs
        .iter()
        .filter(|o| o.set_type == "ADHOC")
        .map(|o| o.id)
        .collect();
    let section_ids: Vec<i64> = uniq_i64(
        page_ovs
            .iter()
            .filter(|o| o.set_type == "CourseSection")
            .filter_map(|o| o.set_id),
    );
    let group_ids: Vec<i64> = uniq_i64(
        page_ovs
            .iter()
            .filter(|o| o.set_type == "Group")
            .filter_map(|o| o.set_id),
    );

    let ov_students = mdb::override_students_for_overrides(pool, &adhoc_ids).await?;
    let all_student_ids = uniq_i64(ov_students.values().flatten().copied());

    // Check if viewer has section-limited enrollments (if so, fallback for exact `visible_enrollments_for`)
    let visible_users: HashSet<i64> = if all_student_ids.is_empty() {
        HashSet::new()
    } else {
        let uid = me.ok_or(Fallback("no user"))?;
        let limited_sections = perm
            .facts
            .enrollments
            .iter()
            .any(|e| {
                e.course == CourseId(course.id)
                    && e.user == UserId(uid)
                    && !e.deleted()
                    && e.limit_privileges_to_course_section
            });
        if limited_sections {
            return Err(Fallback("module_assignment_overrides limited section visibility"));
        }
        mdb::course_student_user_ids(pool, course.id, None).await?
    };

    let user_names = mdb::user_names_by_ids(pool, &all_student_ids).await?;
    let section_names = mdb::section_names_by_ids(pool, &section_ids).await?;
    let group_non_collab = mdb::group_non_collaborative_by_ids(pool, &group_ids).await?;

    let out = module_assignment_overrides_json(
        page_ovs,
        &ov_students,
        &visible_users,
        &user_names,
        &section_names,
        &group_non_collab,
    );
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

/// `ModuleAssignmentOverridesController#bulk_update` (17 reqs).
async fn overrides_bulk_update_action(
    call: Call,
    raw_course: String,
    raw_module: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let module_id = parse_id(&raw_module, "non-numeric context_module_id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[module_id], &[]).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "manage_course_content_edit",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let mods = mdb::context_modules_by_ids(pool, &[module_id]).await?;
    if !mods
        .iter()
        .any(|m| m.context_id == course.id && m.context_type == "Course" && !m.deleted())
    {
        return Ok(call.error(ApiError::NotFound));
    }

    // Validate overrides array shape if present
    if let Some(val) = call.params.value("overrides") {
        if !val.is_array() {
            return Ok(bad_request_err(&call, "List of overrides required"));
        }
        let allow_tags = perm
            .ask(|p| {
                let acc = AccountId(course.account_id);
                p.inherited_setting(acc, "allow_assign_to_differentiation_tags", false)
                    .0
            })
            .await?;
        for ov in val.as_array().unwrap() {
            let has_group = ov.get("group_id").is_some_and(is_present);
            let has_sec = ov.get("course_section_id").is_some_and(is_present);
            let has_studs = ov.get("student_ids").is_some_and(is_present);
            let has_id = ov.get("id").is_some_and(is_present);
            if allow_tags && has_group {
                if has_studs && has_sec {
                    return Ok(bad_request_err(
                        &call,
                        "cannot provide group_id, course_section_id, and student_ids on the same override",
                    ));
                } else if has_sec {
                    return Ok(bad_request_err(
                        &call,
                        "cannot provide group_id and course_section_id on the same override",
                    ));
                } else if has_studs {
                    return Ok(bad_request_err(
                        &call,
                        "cannot provide group_id and student_ids on the same override",
                    ));
                }
            } else if has_group {
                return Ok(bad_request_err(
                    &call,
                    "group_id is not allowed as an override",
                ));
            }
            let any_req = has_id || has_studs || has_sec || (allow_tags && has_group);
            if !any_req {
                let msg = if allow_tags {
                    "id, student_ids, course_section_id, or group_id required with each override"
                } else {
                    "id, student_ids, or course_section_id required with each override"
                };
                return Ok(bad_request_err(&call, msg));
            }
            if has_sec && has_studs {
                return Ok(bad_request_err(
                    &call,
                    "cannot provide course_section_id and student_ids on the same override",
                ));
            }
        }
    }

    // Calls `@context_module.update_assignment_submissions` (SubmissionLifecycleManager)
    Err(Fallback("module_assignment_overrides bulk_update SubmissionLifecycleManager"))
}

fn is_present(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        _ => true,
    }
}

/// `ConditionalRelease::RulesController#index` (24 reqs).
async fn rules_index_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let trigger_id = match call.params.get("trigger_assignment_id").filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_id(raw, "non-numeric trigger_assignment_id")?),
        None => None,
    };
    let includes = ruby_array(&call.params, "include");
    let include_all = includes.iter().any(|s| s == "all");
    let active_only = call.params.boolean("active");

    let rules = mdb::conditional_release_rules_for_course(pool, course.id, trigger_id).await?;
    let out = serialize_rules(pool, &rules, include_all, active_only).await?;
    Ok(call.json(Value::Array(out)))
}

/// `ConditionalRelease::RulesController#show` (4 reqs).
async fn rules_show_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let rule_id = parse_id(&raw_id, "non-numeric rule id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let can_read = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], me.map(UserId), "read"))
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let Some(rule) = mdb::conditional_release_rule_by_id(pool, course.id, rule_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let includes = ruby_array(&call.params, "include");
    let include_all = includes.iter().any(|s| s == "all");
    let mut out = serialize_rules(pool, &[rule], include_all, false).await?;
    Ok(call.json(out.pop().unwrap_or(Value::Null)))
}

async fn rules_create_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            (p.grants(c, me.map(UserId), "manage_assignments_add")
                || p.grants(c, me.map(UserId), "manage_assignments_edit"))
                && p.grants(c, me.map(UserId), "read")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    Err(Fallback("conditional_release rules create nested attributes"))
}

async fn rules_update_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let rule_id = parse_id(&raw_id, "non-numeric rule id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            p.grants(c, me.map(UserId), "manage_assignments_edit")
                && p.grants(c, me.map(UserId), "read")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    if mdb::conditional_release_rule_by_id(pool, course.id, rule_id)
        .await?
        .is_none()
    {
        return Ok(call.error(ApiError::NotFound));
    }

    Err(Fallback("conditional_release rules update nested attributes"))
}

async fn rules_destroy_action(
    call: Call,
    raw_course: String,
    raw_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;
    let rule_id = parse_id(&raw_id, "non-numeric rule id")?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            p.grants(c, me.map(UserId), "manage_assignments_edit")
                && p.grants(c, me.map(UserId), "read")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let Some(rule) = mdb::conditional_release_rule_by_id(pool, course.id, rule_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let now = call.ctx.clock.now_naive();
    mdb::soft_delete_conditional_release_rule(pool, rule.id, now).await?;
    Ok(call.json(json!({ "success": true })))
}

async fn stats_guard(
    call: Call,
    raw_course: String,
    lang: Option<String>,
    require_student_id: bool,
    reason: &'static str,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    check_english(&call, lang.as_deref(), Some(&course)).await?;

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.into_iter().map(UserId).collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = ModPerm::load(&call, scope, None, &[], &[]).await?;
    let allowed = perm
        .ask(|p| {
            p.grants(
                &p.facts.courses[&CourseId(course.id)],
                me.map(UserId),
                "view_all_grades",
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    if call
        .params
        .get("trigger_assignment")
        .filter(|s| !s.is_empty())
        .is_none()
    {
        return Ok(bad_request_msg(&call, "trigger_assignment required"));
    }
    if require_student_id
        && call
            .params
            .get("student_id")
            .filter(|s| !s.is_empty())
            .is_none()
    {
        return Ok(bad_request_msg(&call, "student_id required"));
    }

    Err(Fallback(reason))
}

async fn serialize_rules(
    pool: &canvas_db::PgPool,
    rules: &[mdb::ConditionalReleaseRuleRow],
    include_all: bool,
    active_only: bool,
) -> Result<Vec<Value>, Fallback> {
    if rules.is_empty() {
        return Ok(vec![]);
    }
    let rule_ids: Vec<i64> = rules.iter().map(|r| r.id).collect();
    let need_children = include_all || active_only;
    let mut ranges_by_rule: HashMap<i64, Vec<mdb::ScoringRangeRow>> = HashMap::new();
    let mut sets_by_range: HashMap<i64, Vec<mdb::AssignmentSetRow>> = HashMap::new();
    let mut assocs_by_set: HashMap<i64, Vec<mdb::AssignmentSetAssocRow>> = HashMap::new();

    if need_children {
        let ranges = mdb::scoring_ranges_for_rules(pool, &rule_ids).await?;
        let range_ids: Vec<i64> = ranges.iter().map(|r| r.id).collect();
        let sets = mdb::assignment_sets_for_ranges(pool, &range_ids).await?;
        let set_ids: Vec<i64> = sets.iter().map(|s| s.id).collect();
        let assocs = mdb::assignment_set_assocs_for_sets(pool, &set_ids).await?;

        for a in assocs {
            if let Some(sid) = a.assignment_set_id {
                assocs_by_set.entry(sid).or_default().push(a);
            }
        }
        for s in sets {
            sets_by_range.entry(s.scoring_range_id).or_default().push(s);
        }
        for r in ranges {
            ranges_by_rule.entry(r.rule_id).or_default().push(r);
        }
    }

    let mut out = Vec::with_capacity(rules.len());
    for rule in rules {
        if active_only {
            let has_assoc = ranges_by_rule
                .get(&rule.id)
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .any(|sr| {
                    sets_by_range
                        .get(&sr.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[])
                        .iter()
                        .any(|s| {
                            assocs_by_set
                                .get(&s.id)
                                .is_some_and(|v| !v.is_empty())
                        })
                });
            if !has_assoc {
                continue;
            }
        }
        let mut m = Map::new();
        m.insert("id".into(), rule.id.into());
        m.insert(
            "course_id".into(),
            rule.course_id.map_or(Value::Null, Into::into),
        );
        m.insert(
            "trigger_assignment_id".into(),
            rule.trigger_assignment_id.map_or(Value::Null, Into::into),
        );
        m.insert("created_at".into(), time(Some(rule.created_at)));
        m.insert("updated_at".into(), time(Some(rule.updated_at)));

        if include_all {
            let sr_json: Vec<Value> = ranges_by_rule
                .get(&rule.id)
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .map(|sr| {
                    let mut srm = Map::new();
                    srm.insert("id".into(), sr.id.into());
                    srm.insert("rule_id".into(), sr.rule_id.into());
                    srm.insert("lower_bound".into(), opt_bound(sr.lower_bound));
                    srm.insert("upper_bound".into(), opt_bound(sr.upper_bound));
                    srm.insert(
                        "position".into(),
                        sr.position.map_or(Value::Null, Into::into),
                    );
                    srm.insert("created_at".into(), time(Some(sr.created_at)));
                    srm.insert("updated_at".into(), time(Some(sr.updated_at)));
                    let sets_json: Vec<Value> = sets_by_range
                        .get(&sr.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[])
                        .iter()
                        .map(|s| {
                            let mut sm = Map::new();
                            sm.insert("id".into(), s.id.into());
                            sm.insert("scoring_range_id".into(), s.scoring_range_id.into());
                            sm.insert(
                                "position".into(),
                                s.position.map_or(Value::Null, Into::into),
                            );
                            sm.insert("created_at".into(), time(Some(s.created_at)));
                            sm.insert("updated_at".into(), time(Some(s.updated_at)));
                            let assocs_json: Vec<Value> = assocs_by_set
                                .get(&s.id)
                                .map(Vec::as_slice)
                                .unwrap_or(&[])
                                .iter()
                                .map(|a| {
                                    let mut am = Map::new();
                                    am.insert("id".into(), a.id.into());
                                    am.insert(
                                        "assignment_set_id".into(),
                                        a.assignment_set_id.map_or(Value::Null, Into::into),
                                    );
                                    am.insert(
                                        "assignment_id".into(),
                                        a.assignment_id.map_or(Value::Null, Into::into),
                                    );
                                    am.insert(
                                        "position".into(),
                                        a.position.map_or(Value::Null, Into::into),
                                    );
                                    am.insert("created_at".into(), time(Some(a.created_at)));
                                    am.insert("updated_at".into(), time(Some(a.updated_at)));
                                    Value::Object(am)
                                })
                                .collect();
                            sm.insert(
                                "assignment_set_associations".into(),
                                Value::Array(assocs_json),
                            );
                            Value::Object(sm)
                        })
                        .collect();
                    srm.insert("assignment_sets".into(), Value::Array(sets_json));
                    Value::Object(srm)
                })
                .collect();
            m.insert("scoring_ranges".into(), Value::Array(sr_json));
        }

        out.push(Value::Object(m));
    }
    Ok(out)
}

fn opt_bound(b: Option<f64>) -> Value {
    // Postgres `numeric` serializes as string in Rails ActiveRecord JSON (BigDecimal -> string)!
    match b {
        Some(f) => Value::String(if f.fract() == 0.0 {
            format!("{f:.1}")
        } else {
            format!("{f}")
        }),
        None => Value::Null,
    }
}
