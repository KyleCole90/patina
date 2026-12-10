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
    find_course, no_content, parse_id, require_user, ruby_array, unauthorized,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};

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
    Path((course, module_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        convert_tag_overrides_action(call, course, module_id, lang)
    })
    .await
}

/// `module_assignment_overrides#convert_tag_overrides_to_adhoc_overrides`
/// (`DifferentiationTag::Converters::ContextModuleOverrideConverter`).
async fn convert_tag_overrides_action(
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
    // `check_authorized_action` runs before `require_context_module`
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

    let tag_overrides = mdb::module_tag_overrides(pool, module_id).await?;
    if tag_overrides.is_empty() {
        return Ok(no_content());
    }
    let group_ids: Vec<i64> = tag_overrides.iter().map(|(_, g)| *g).collect();
    let overridden: HashSet<i64> = mdb::module_adhoc_override_user_ids(pool, module_id).await?.into_iter().collect();
    let students: Vec<i64> = mdb::groups_user_ids(pool, &group_ids)
        .await?
        .into_iter()
        .filter(|u| !overridden.contains(u))
        .collect();

    use canvas_db::assignment_versions as av;
    let now = call.ctx.clock.now_naive();
    let version_err = Fallback::after_write;
    if !students.is_empty() {
        // `create!(set_type: "ADHOC")`: `set_title_if_needed` runs before any
        // student is attached
        let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
        let oid = mdb::insert_module_override_row(
            &mut tx,
            module_id,
            course.root_account_id,
            "ADHOC",
            None,
            "No Title",
            now,
        )
        .await?;
        tx.commit().await?;
        let attrs = av::load_override_attrs(pool, oid).await.map_err(version_err)?;
        let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
        av::insert_typed_version(&mut tx, "AssignmentOverride", oid, &attrs.new_record_version_yaml(), av::OVERRIDE_KEEP, now)
            .await?;
        tx.commit().await?;
        mdb::upsert_module_override_students(pool, module_id, oid, &students, now).await?;
    }
    // `tag_overrides.destroy_all`: each `destroy` saves `workflow_state` and
    // the title `default_values` sets, after the scope's `context_module_id`
    for (oid, _) in &tag_overrides {
        let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
        mdb::delete_module_overrides(&mut tx, module_id, &[*oid], now).await?;
        tx.commit().await?;
        let attrs = av::load_override_attrs(pool, *oid).await.map_err(version_err)?;
        let yaml = attrs.version_yaml(&["context_module_id", "workflow_state", "title"]);
        let mut tx = pool.begin().await.map_err(crate::api::Fallback::after_write)?;
        av::insert_typed_version(&mut tx, "AssignmentOverride", *oid, &yaml, av::OVERRIDE_KEEP, now).await?;
        tx.commit().await?;
    }
    Ok(no_content())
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
        stats_students_per_range_action(call, course, lang)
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
        stats_student_details_action(call, course, lang)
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
        .ok_or(Fallback::INVALID_PAGE)?;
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

    let visible_users: HashSet<i64> = if all_student_ids.is_empty() {
        HashSet::new()
    } else {
        let uid = me.expect("require_user returned without a login");
        if mdb::user_has_section_limited_enrollment(pool, course.id, uid).await? {
            let enrs = mdb::course_enrollments_for_users(pool, course.id, &[uid]).await?;
            let sec_ids: Vec<i64> = uniq_i64(
                enrs.iter()
                    .filter(|e| matches!(e.workflow_state.as_str(), "active" | "invited" | "creation_pending"))
                    .map(|e| e.course_section_id),
            );
            mdb::course_student_user_ids(pool, course.id, Some(&sec_ids)).await?
        } else {
            mdb::course_student_user_ids(pool, course.id, None).await?
        }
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
    let allow_tags = perm
        .ask(|p| {
            let acc = AccountId(course.account_id);
            p.inherited_setting(acc, "allow_assign_to_differentiation_tags", false)
                .0
        })
        .await?;
    let items: &[Param] = match call.params.value("overrides") {
        None | Some(Param::Null) => &[],
        Some(Param::List(list)) => list.as_slice(),
        Some(_) => return Ok(bad_request_err(&call, "List of overrides required")),
    };
    for ov in items {
        let has_group = ov.get("group_id").is_some_and(param_present);
        let has_sec = ov.get("course_section_id").is_some_and(param_present);
        let has_studs = ov.get("student_ids").is_some_and(param_present);
        let has_id = ov.get("id").is_some_and(param_present);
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

    let (asg_ids, auditable_ids, has_subs) =
        mdb::module_assignment_ids_for_slm(pool, module_id).await?;
    // test mode recomputes inline; otherwise a job is enqueued below
    let recompute = if call.ctx.app.test_mode {
        super::slm::Recompute::plan(&call, course.id, asg_ids.clone()).await?
    } else {
        None
    };

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let course_gid = default_shard * 10_000_000_000_000 + course.id;

    struct ParsedOverride {
        id: Option<i64>,
        title: Option<String>,
        sec_id: Option<i64>,
        group_id: Option<i64>,
        student_ids: Option<Vec<i64>>,
    }
    let mut parsed_overrides = Vec::with_capacity(items.len());
    let mut update_ids = Vec::new();
    for ov in items {
        let id = match ov.get("id").filter(|v| param_present(v)) {
            Some(v) => {
                let n = crate::api::raised::param_to_i(v).map_err(crate::api::raised::before_write)?;
                let id_i64 = i64::try_from(n).unwrap_or(0);
                update_ids.push(id_i64);
                Some(id_i64)
            }
            None => None,
        };
        let title = ov.get("title").filter(|v| param_present(v)).and_then(param_as_str);
        let sec_id = match ov.get("course_section_id").filter(|v| param_present(v)) {
            Some(v) => match param_as_str(v) {
                Some(raw) => match crate::api::find::find_id(&raw)? {
                    Some(id) => Some(id),
                    None => return Ok(call.error(ApiError::NotFound)),
                },
                None => return Ok(call.error(ApiError::NotFound)),
            },
            None => None,
        };
        let group_id = match ov.get("group_id").filter(|v| param_present(v)) {
            Some(v) if allow_tags => match param_as_str(v) {
                Some(raw) => match crate::api::find::find_id(&raw)? {
                    Some(id) => Some(id),
                    None => return Ok(call.error(ApiError::NotFound)),
                },
                None => return Ok(call.error(ApiError::NotFound)),
            },
            _ => None,
        };
        let student_ids = match ov.get("student_ids").filter(|v| param_present(v)) {
            Some(Param::List(arr)) => {
                let mut out = Vec::with_capacity(arr.len());
                for s in arr {
                    let n = crate::api::raised::param_to_i(s).map_err(crate::api::raised::before_write)?;
                    out.push(i64::try_from(n).unwrap_or(0));
                }
                Some(uniq_i64(out))
            }
            Some(other) => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method 'map' for {}", crate::api::raised::receiver(other)),
                ));
            }
            None => None,
        };
        parsed_overrides.push(ParsedOverride { id, title, sec_id, group_id, student_ids });
    }

    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let existing_ids = mdb::module_active_override_ids(&mut tx, module_id).await?;
    let to_delete: Vec<i64> = existing_ids
        .into_iter()
        .filter(|id| !update_ids.contains(id))
        .collect();
    mdb::delete_module_overrides(&mut tx, module_id, &to_delete, now).await?;

    for ov in parsed_overrides {
        let opt_title = ov.title;
        let opt_sec = ov.sec_id;
        let opt_group = ov.group_id;
        let opt_students = ov.student_ids;

        if let Some(oid) = ov.id {
            let Some((_, cur_set_type, cur_set_id, cur_title)) =
                mdb::find_active_module_override(&mut tx, module_id, oid).await?
            else {
                return Ok(call.error(ApiError::NotFound));
            };
            let mut new_set_type = cur_set_type.unwrap_or_else(|| "ADHOC".into());
            let mut new_set_id = cur_set_id;
            let mut new_title = opt_title.unwrap_or(cur_title);

            if let Some(sec_id) = opt_sec {
                if new_set_type == "ADHOC" {
                    mdb::clear_override_students(&mut tx, oid).await?;
                }
                let Some(sec_name) = mdb::course_section_name(&mut tx, course.id, sec_id).await?
                else {
                    return Ok(call.error(ApiError::NotFound));
                };
                new_set_type = "CourseSection".into();
                new_set_id = Some(sec_id);
                new_title = sec_name;
            } else if let Some(gid) = opt_group {
                let Some(gname) = mdb::non_collab_group_name(&mut tx, course.id, gid).await? else {
                    return Ok(call.error(ApiError::NotFound));
                };
                if new_set_type == "ADHOC" {
                    mdb::clear_override_students(&mut tx, oid).await?;
                }
                new_set_type = "Group".into();
                new_set_id = Some(gid);
                new_title = gname;
            } else if let Some(sids) = opt_students {
                let valid = mdb::course_student_ids_in(&mut tx, course.id, &sids).await?;
                new_set_type = "ADHOC".into();
                new_set_id = None;
                mdb::sync_module_override_students(
                    &mut tx,
                    module_id,
                    oid,
                    course.root_account_id,
                    &valid,
                    now,
                )
                .await?;
            }
            mdb::update_module_override_row(
                &mut tx,
                oid,
                &new_set_type,
                new_set_id,
                &new_title,
                now,
            )
            .await?;
        } else {
            // Create new override
            if let Some(sec_id) = opt_sec {
                let Some(sec_name) = mdb::course_section_name(&mut tx, course.id, sec_id).await?
                else {
                    return Ok(call.error(ApiError::NotFound));
                };
                mdb::insert_module_override_row(
                    &mut tx,
                    module_id,
                    course.root_account_id,
                    "CourseSection",
                    Some(sec_id),
                    &sec_name,
                    now,
                )
                .await?;
            } else if let Some(gid) = opt_group {
                let Some(gname) = mdb::non_collab_group_name(&mut tx, course.id, gid).await? else {
                    return Ok(call.error(ApiError::NotFound));
                };
                mdb::insert_module_override_row(
                    &mut tx,
                    module_id,
                    course.root_account_id,
                    "Group",
                    Some(gid),
                    &gname,
                    now,
                )
                .await?;
            } else if let Some(sids) = opt_students {
                let valid = mdb::course_student_ids_in(&mut tx, course.id, &sids).await?;
                let title = opt_title.unwrap_or_else(|| match valid.len() {
                    0 => "No Title".into(),
                    1 => "1 student".into(),
                    n => format!("{n} students"),
                });
                let new_oid = mdb::insert_module_override_row(
                    &mut tx,
                    module_id,
                    course.root_account_id,
                    "ADHOC",
                    None,
                    &title,
                    now,
                )
                .await?;
                mdb::sync_module_override_students(
                    &mut tx,
                    module_id,
                    new_oid,
                    course.root_account_id,
                    &valid,
                    now,
                )
                .await?;
            }
        }
    }

    mdb::touch_course_conn(&mut tx, course.id, now).await?;
    if !asg_ids.is_empty() && !call.ctx.app.test_mode {
        let (slm_job, slm_opts) = canvas_jobs::ruby::submission_lifecycle_manager_recompute_course(
            course.id,
            course_gid,
            asg_ids,
            auditable_ids,
            true,
            me,
            "rust:module_assignment_overrides#bulk_update",
            has_subs,
            shard_opt,
        );
        canvas_jobs::ruby::enqueue(&mut tx, &slm_job, &slm_opts, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    tx.commit().await?;
    if let Some(r) = recompute {
        r.run(&call, course.id, course.root_account_id).await?;
    }
    Ok(no_content())
}

fn param_as_str(v: &Param) -> Option<String> {
    v.text().map(str::to_string)
}

fn param_present(v: &Param) -> bool {
    match v {
        Param::Null => false,
        Param::Str(s) => !s.trim().is_empty(),
        Param::List(a) => !a.is_empty(),
        Param::Hash(m) => !m.is_empty(),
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

struct CrAssocInput {
    id: Option<i64>,
    assignment_id: Option<i64>,
    position: Option<i32>,
}

struct CrSetInput {
    id: Option<i64>,
    position: Option<i32>,
    associations: Option<Vec<CrAssocInput>>,
}

struct CrRangeInput {
    id: Option<i64>,
    lower_bound: Option<Option<f64>>,
    upper_bound: Option<Option<f64>>,
    lower_bad: bool,
    upper_bad: bool,
    position: Option<i32>,
    assignment_sets: Option<Vec<CrSetInput>>,
}

fn parse_opt_i64_param(v: Option<&Param>) -> Result<Option<i64>, ()> {
    match v {
        None | Some(Param::Null) => Ok(None),
        Some(Param::Str(s) | Param::Num(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse::<i64>().map(Some).map_err(|_| ())
            }
        }
        _ => Err(()),
    }
}

fn parse_opt_f64_param(v: Option<&Param>) -> Result<Option<f64>, ()> {
    match v {
        None | Some(Param::Null) => Ok(None),
        Some(Param::Str(s) | Param::Num(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else {
                t.parse::<f64>().ok().filter(|f| f.is_finite()).map(Some).ok_or(())
            }
        }
        _ => Err(()),
    }
}

fn parse_cr_ranges(
    raw: Option<&Param>,
    allow_id: bool,
    force_order: bool,
) -> Result<Option<Vec<CrRangeInput>>, Fallback> {
    let Some(val) = raw else {
        return Ok(None);
    };
    if matches!(val, Param::Null) {
        return Ok(None);
    }
    let Param::List(list) = val else {
        return Err(Fallback::raised(
            "NoMethodError",
            format!("undefined method 'each' for {}", crate::api::raised::receiver(val)),
        ));
    };
    let mut out = Vec::with_capacity(list.len());
    for (r_idx, item) in list.iter().enumerate() {
        let Param::Hash(map) = item else {
            return Err(Fallback::raised(
                "ArgumentError",
                format!(
                    "Hash or Array expected for attribute 'scoring_ranges_attributes', got {}",
                    crate::api::raised::receiver(item)
                ),
            ));
        };
        let id = if allow_id {
            parse_opt_i64_param(map.get("id")).ok().flatten()
        } else {
            None
        };
        let (lower_bound, lower_bad) = match map.get("lower_bound") {
            None => (None, false),
            Some(v) => match parse_opt_f64_param(Some(v)) {
                Ok(f) => (Some(f), false),
                Err(()) => (Some(None), true),
            },
        };
        let (upper_bound, upper_bad) = match map.get("upper_bound") {
            None => (None, false),
            Some(v) => match parse_opt_f64_param(Some(v)) {
                Ok(f) => (Some(f), false),
                Err(()) => (Some(None), true),
            },
        };
        let position = if force_order {
            Some((r_idx + 1) as i32)
        } else {
            parse_opt_i64_param(map.get("position"))
                .ok()
                .flatten()
                .and_then(|n| i32::try_from(n).ok())
                .or(Some((r_idx + 1) as i32))
        };
        let assignment_sets = match map.get("assignment_sets") {
            None | Some(Param::Null) => None,
            Some(Param::List(slist)) => {
                let mut sets = Vec::with_capacity(slist.len());
                for (s_idx, sitem) in slist.iter().enumerate() {
                    let Param::Hash(smap) = sitem else {
                        return Err(Fallback::raised(
                            "ArgumentError",
                            format!(
                                "Hash or Array expected for attribute 'assignment_sets_attributes', got {}",
                                crate::api::raised::receiver(sitem)
                            ),
                        ));
                    };
                    let sid = if allow_id {
                        parse_opt_i64_param(smap.get("id")).ok().flatten()
                    } else {
                        None
                    };
                    let spos = if force_order {
                        Some((s_idx + 1) as i32)
                    } else {
                        parse_opt_i64_param(smap.get("position"))
                            .ok()
                            .flatten()
                            .and_then(|n| i32::try_from(n).ok())
                            .or(Some((s_idx + 1) as i32))
                    };
                    let associations = match smap.get("assignment_set_associations") {
                        None | Some(Param::Null) => None,
                        Some(Param::List(alist)) => {
                            let mut assocs = Vec::with_capacity(alist.len());
                            for (a_idx, aitem) in alist.iter().enumerate() {
                                let Param::Hash(amap) = aitem else {
                                    return Err(Fallback::raised(
                                        "ArgumentError",
                                        format!(
                                            "Hash or Array expected for attribute 'assignment_set_associations_attributes', got {}",
                                            crate::api::raised::receiver(aitem)
                                        ),
                                    ));
                                };
                                let aid = if allow_id {
                                    parse_opt_i64_param(amap.get("id")).ok().flatten()
                                } else {
                                    None
                                };
                                let assignment_id =
                                    parse_opt_i64_param(amap.get("assignment_id")).ok().flatten();
                                let apos = if force_order {
                                    Some((a_idx + 1) as i32)
                                } else {
                                    parse_opt_i64_param(amap.get("position"))
                                        .ok()
                                        .flatten()
                                        .and_then(|n| i32::try_from(n).ok())
                                        .or(Some((a_idx + 1) as i32))
                                };
                                assocs.push(CrAssocInput {
                                    id: aid,
                                    assignment_id,
                                    position: apos,
                                });
                            }
                            Some(assocs)
                        }
                        Some(other) => {
                            return Err(Fallback::raised(
                                "NoMethodError",
                                format!("undefined method 'each' for {}", crate::api::raised::receiver(other)),
                            ));
                        }
                    };
                    sets.push(CrSetInput {
                        id: sid,
                        position: spos,
                        associations,
                    });
                }
                Some(sets)
            }
            Some(other) => {
                return Err(Fallback::raised(
                    "NoMethodError",
                    format!("undefined method 'each' for {}", crate::api::raised::receiver(other)),
                ));
            }
        };
        out.push(CrRangeInput {
            id,
            lower_bound,
            upper_bound,
            lower_bad,
            upper_bad,
            position,
            assignment_sets,
        });
    }
    Ok(Some(out))
}

fn cr_validation_err(call: &Call, key: &str, msg: &str) -> Response {
    let mut inner = Map::new();
    inner.insert(
        key.into(),
        json!([{
            "attribute": key,
            "message": msg,
            "type": msg,
        }]),
    );
    super::web_status_json(
        call,
        axum::http::StatusCode::BAD_REQUEST,
        json!({ "errors": Value::Object(inner) }),
    )
}

async fn validate_cr_ranges(
    call: &Call,
    pool: &canvas_db::PgPool,
    course_id: i64,
    trigger_id: i64,
    ranges: &[CrRangeInput],
    existing_ranges: Option<&HashMap<i64, mdb::ScoringRangeRow>>,
) -> Result<Option<Response>, Fallback> {
    let mut check_asg_ids: Vec<i64> = Vec::new();
    for r in ranges {
        if r.lower_bad {
            return Ok(Some(cr_validation_err(call, "scoring_ranges.lower_bound", "is not a number")));
        }
        if r.upper_bad {
            return Ok(Some(cr_validation_err(call, "scoring_ranges.upper_bound", "is not a number")));
        }
        let ex = r.id.and_then(|id| existing_ranges.and_then(|m| m.get(&id)));
        let lb = r.lower_bound.unwrap_or_else(|| ex.and_then(|e| e.lower_bound));
        let ub = r.upper_bound.unwrap_or_else(|| ex.and_then(|e| e.upper_bound));
        if lb.is_some_and(|v| v < 0.0) {
            return Ok(Some(cr_validation_err(
                call,
                "scoring_ranges.lower_bound",
                "must be greater than or equal to 0",
            )));
        }
        if ub.is_some_and(|v| v < 0.0) {
            return Ok(Some(cr_validation_err(
                call,
                "scoring_ranges.upper_bound",
                "must be greater than or equal to 0",
            )));
        }
        if lb.is_none() && ub.is_none() {
            return Ok(Some(cr_validation_err(
                call,
                "scoring_ranges.base",
                "one bound must exist",
            )));
        }
        if let (Some(l), Some(u)) = (lb, ub) {
            if l > u {
                return Ok(Some(cr_validation_err(
                    call,
                    "scoring_ranges.base",
                    "lower bound must be less than upper bound",
                )));
            }
        }
        if let Some(sets) = &r.assignment_sets {
            for s in sets {
                if let Some(assocs) = &s.associations {
                    let mut seen_asgs = HashSet::new();
                    for a in assocs {
                        let Some(aid) = a.assignment_id else {
                            return Ok(Some(cr_validation_err(
                                call,
                                "scoring_ranges.assignment_sets.assignment_set_associations.assignment_id",
                                "can't be blank",
                            )));
                        };
                        if aid == trigger_id {
                            return Ok(Some(cr_validation_err(
                                call,
                                "scoring_ranges.assignment_sets.assignment_set_associations.assignment_id",
                                "can't match rule trigger_assignment_id",
                            )));
                        }
                        if !seen_asgs.insert(aid) {
                            return Ok(Some(cr_validation_err(
                                call,
                                "scoring_ranges.assignment_sets.assignment_set_associations.assignment_id",
                                "has already been taken",
                            )));
                        }
                        check_asg_ids.push(aid);
                    }
                }
            }
        }
    }
    let check_asg_ids = uniq_i64(check_asg_ids);
    if !check_asg_ids.is_empty() {
        let valid_in_course = mdb::assignment_ids_in_course(pool, course_id, &check_asg_ids).await?;
        for aid in &check_asg_ids {
            if !valid_in_course.contains(aid) {
                return Ok(Some(cr_validation_err(
                    call,
                    "scoring_ranges.assignment_sets.assignment_set_associations.assignment_id",
                    "invalid assignment",
                )));
            }
        }
    }
    Ok(None)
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
            (p.grants(c, me.map(UserId), "manage_assignments_add")
                || p.grants(c, me.map(UserId), "manage_assignments_edit"))
                && p.grants(c, me.map(UserId), "read")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let trigger_id = match parse_opt_i64_param(call.params.value("trigger_assignment_id")) {
        Ok(Some(id)) if id > 0 => id,
        _ => return Ok(cr_validation_err(&call, "trigger_assignment_id", "can't be blank")),
    };
    let valid_trig = mdb::assignment_ids_in_course(pool, course.id, &[trigger_id]).await?;
    if !valid_trig.contains(&trigger_id) {
        return Ok(cr_validation_err(
            &call,
            "trigger_assignment_id",
            "invalid trigger assignment",
        ));
    }

    let ranges = parse_cr_ranges(call.params.value("scoring_ranges"), false, false)?;
    if let Some(ref rs) = ranges {
        if let Some(err_res) =
            validate_cr_ranges(&call, pool, course.id, trigger_id, rs, None).await?
        {
            return Ok(err_res);
        }
    }

    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let created = mdb::insert_conditional_release_rule(
        &mut tx,
        course.id,
        trigger_id,
        course.root_account_id,
        now,
    )
    .await?;

    if let Some(rs) = ranges {
        for (r_idx, r) in rs.iter().enumerate() {
            let pos = r.position.unwrap_or((r_idx + 1) as i32);
            let lb = r.lower_bound.flatten();
            let ub = r.upper_bound.flatten();
            let rid = mdb::insert_scoring_range(
                &mut tx,
                created.id,
                lb,
                ub,
                pos,
                course.root_account_id,
                now,
            )
            .await?;
            if let Some(ref sets) = r.assignment_sets {
                for (s_idx, s) in sets.iter().enumerate() {
                    let spos = s.position.unwrap_or((s_idx + 1) as i32);
                    let sid = mdb::insert_assignment_set(
                        &mut tx,
                        rid,
                        spos,
                        course.root_account_id,
                        now,
                    )
                    .await?;
                    if let Some(ref assocs) = s.associations {
                        for (a_idx, a) in assocs.iter().enumerate() {
                            if let Some(aid) = a.assignment_id {
                                let apos = a.position.unwrap_or((a_idx + 1) as i32);
                                mdb::insert_assignment_set_assoc(
                                    &mut tx,
                                    sid,
                                    aid,
                                    apos,
                                    course.root_account_id,
                                    now,
                                )
                                .await?;
                            }
                        }
                    }
                }
            }
        }
    }
    tx.commit().await?;

    let mut out = serialize_rules(pool, &[created], true, false).await?;
    Ok(call.json(out.pop().unwrap_or(Value::Null)))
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

    let Some(rule) = mdb::conditional_release_rule_by_id(pool, course.id, rule_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let new_trigger_id = if let Some(tv) = call.params.value("trigger_assignment_id") {
        let tid = match parse_opt_i64_param(Some(tv)) {
            Ok(Some(id)) if id > 0 => id,
            _ => {
                return Ok(cr_validation_err(
                    &call,
                    "trigger_assignment_id",
                    "invalid trigger assignment",
                ));
            }
        };
        if Some(tid) != rule.trigger_assignment_id {
            let valid = mdb::assignment_ids_in_course(pool, course.id, &[tid]).await?;
            if !valid.contains(&tid) {
                return Ok(cr_validation_err(
                    &call,
                    "trigger_assignment_id",
                    "invalid trigger assignment",
                ));
            }
        }
        tid
    } else {
        rule.trigger_assignment_id.unwrap_or(0)
    };

    let existing_ranges_vec = mdb::scoring_ranges_for_rules(pool, &[rule.id]).await?;
    let existing_ranges_map: HashMap<i64, mdb::ScoringRangeRow> =
        existing_ranges_vec.into_iter().map(|r| (r.id, r)).collect();

    let ranges = parse_cr_ranges(call.params.value("scoring_ranges"), true, true)?;
    if let Some(ref rs) = ranges {
        if let Some(err_res) = validate_cr_ranges(
            &call,
            pool,
            course.id,
            new_trigger_id,
            rs,
            Some(&existing_ranges_map),
        )
        .await?
        {
            return Ok(err_res);
        }
    }

    let now = call.ctx.clock.now_naive();
    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let updated_rule = if Some(new_trigger_id) != rule.trigger_assignment_id {
        mdb::update_conditional_release_rule_trigger(&mut tx, rule.id, new_trigger_id, now).await?
    } else {
        rule
    };

    if let Some(rs) = ranges {
        let existing_rids = mdb::active_scoring_range_ids_for_rule_conn(&mut tx, updated_rule.id).await?;
        let mut keep_rids: Vec<i64> = Vec::new();
        for (r_idx, r) in rs.iter().enumerate() {
            let pos = r.position.unwrap_or((r_idx + 1) as i32);
            let rid = if let Some(id) = r.id {
                if !existing_rids.contains(&id) {
                    return Ok(call.error(ApiError::NotFound));
                }
                let ex = existing_ranges_map.get(&id);
                let lb = r.lower_bound.unwrap_or_else(|| ex.and_then(|e| e.lower_bound));
                let ub = r.upper_bound.unwrap_or_else(|| ex.and_then(|e| e.upper_bound));
                mdb::update_scoring_range(&mut tx, id, lb, ub, pos, now).await?;
                keep_rids.push(id);
                id
            } else {
                let lb = r.lower_bound.flatten();
                let ub = r.upper_bound.flatten();
                let nid = mdb::insert_scoring_range(
                    &mut tx,
                    updated_rule.id,
                    lb,
                    ub,
                    pos,
                    course.root_account_id,
                    now,
                )
                .await?;
                keep_rids.push(nid);
                nid
            };

            if let Some(ref sets) = r.assignment_sets {
                let existing_sids = mdb::active_assignment_set_ids_for_range_conn(&mut tx, rid).await?;
                let mut keep_sids: Vec<i64> = Vec::new();
                for (s_idx, s) in sets.iter().enumerate() {
                    let spos = s.position.unwrap_or((s_idx + 1) as i32);
                    let sid = if let Some(id) = s.id {
                        if !existing_sids.contains(&id) {
                            return Ok(call.error(ApiError::NotFound));
                        }
                        mdb::update_assignment_set_position(&mut tx, id, spos, now).await?;
                        keep_sids.push(id);
                        id
                    } else {
                        let nid = mdb::insert_assignment_set(
                            &mut tx,
                            rid,
                            spos,
                            course.root_account_id,
                            now,
                        )
                        .await?;
                        keep_sids.push(nid);
                        nid
                    };

                    if let Some(ref assocs) = s.associations {
                        let existing_aids = mdb::active_assoc_ids_for_set_conn(&mut tx, sid).await?;
                        let mut keep_aids: Vec<i64> = Vec::new();
                        for (a_idx, a) in assocs.iter().enumerate() {
                            let apos = a.position.unwrap_or((a_idx + 1) as i32);
                            let Some(asg_id) = a.assignment_id else { continue };
                            if let Some(id) = a.id {
                                if !existing_aids.contains(&id) {
                                    return Ok(call.error(ApiError::NotFound));
                                }
                                mdb::update_assignment_set_assoc(&mut tx, id, asg_id, apos, now)
                                    .await?;
                                keep_aids.push(id);
                            } else {
                                let nid = mdb::insert_assignment_set_assoc(
                                    &mut tx,
                                    sid,
                                    asg_id,
                                    apos,
                                    course.root_account_id,
                                    now,
                                )
                                .await?;
                                keep_aids.push(nid);
                            }
                        }
                        mdb::soft_delete_assignment_set_assocs_except(&mut tx, sid, &keep_aids, now)
                            .await?;
                    }
                }
                mdb::soft_delete_assignment_sets_except(&mut tx, rid, &keep_sids, now).await?;
            }
        }
        mdb::soft_delete_scoring_ranges_except(&mut tx, updated_rule.id, &keep_rids, now).await?;
    }
    tx.commit().await?;

    let mut out = serialize_rules(pool, &[updated_rule], true, false).await?;
    Ok(call.json(out.pop().unwrap_or(Value::Null)))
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

pub(super) fn cr_percent_from_points(points: Option<f64>, points_possible: Option<f64>) -> Option<f64> {
    let pts = points?;
    let pp = points_possible.unwrap_or(0.0);
    if pp != 0.0 {
        Some(pts / pp)
    } else {
        Some(pts / 100.0)
    }
}

fn cr_scoring_range_contains(sr: &mdb::ScoringRangeRow, score: f64) -> bool {
    if sr.lower_bound.is_some_and(|lb| lb > score) {
        return false;
    }
    let at_100 = (score * 100.0).round() as i64 == 100;
    if let Some(ub) = sr.upper_bound {
        if at_100 && (ub * 100.0).round() as i64 == 100 {
            if ub < score {
                return false;
            }
        } else if ub <= score {
            return false;
        }
    }
    true
}

pub(super) fn cr_matching_range_ids(ranges: &[mdb::ScoringRangeRow], score: f64) -> Vec<i64> {
    let at_100 = (score * 100.0).round() as i64 == 100;
    let matching: Vec<&mdb::ScoringRangeRow> = ranges
        .iter()
        .filter(|sr| cr_scoring_range_contains(sr, score))
        .collect();
    if at_100 {
        matching
            .into_iter()
            .min_by(|a, b| {
                let a_nil = if a.lower_bound.is_none() { 1 } else { 0 };
                let b_nil = if b.lower_bound.is_none() { 1 } else { 0 };
                a_nil
                    .cmp(&b_nil)
                    .then_with(|| {
                        let al = -a.lower_bound.unwrap_or(0.0);
                        let bl = -b.lower_bound.unwrap_or(0.0);
                        al.total_cmp(&bl)
                    })
                    .then_with(|| a.position.cmp(&b.position))
            })
            .map(|sr| vec![sr.id])
            .unwrap_or_default()
    } else {
        matching.into_iter().map(|sr| sr.id).collect()
    }
}

fn cr_compute_trend(old_score: Option<f64>, new_scores: &[f64]) -> Option<i64> {
    let old = old_score?;
    if new_scores.is_empty() {
        return None;
    }
    let avg = new_scores.iter().sum::<f64>() / (new_scores.len() as f64);
    let diff = avg - old;
    if diff >= 0.03 {
        Some(1)
    } else if diff <= -0.03 {
        Some(-1)
    } else {
        Some(0)
    }
}

fn cr_rule_as_json(rule: &mdb::ConditionalReleaseRuleRow, root_account_id: i64) -> Value {
    json!({
        "rule": {
            "id": rule.id,
            "course_id": rule.course_id,
            "trigger_assignment_id": rule.trigger_assignment_id,
            "deleted_at": Value::Null,
            "root_account_id": root_account_id,
            "created_at": time(Some(rule.created_at)),
            "updated_at": time(Some(rule.updated_at)),
        }
    })
}

async fn stats_students_per_range_action(
    call: Call,
    raw_course: String,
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
    let Some(raw_trig) = call
        .params
        .get("trigger_assignment")
        .filter(|s| !s.is_empty())
    else {
        return Ok(bad_request_msg(&call, "trigger_assignment required"));
    };
    let trig_id = parse_id(raw_trig, "non-numeric trigger_assignment")?;

    let rules = mdb::conditional_release_rules_for_course(pool, course.id, Some(trig_id)).await?;
    let Some(rule) = rules.into_iter().next() else {
        return Ok(call.error(ApiError::NotFound));
    };

    let include_trends = ruby_array(&call.params, "include")
        .iter()
        .any(|s| s == "trends");
    let ranges = mdb::scoring_ranges_for_rules(pool, &[rule.id]).await?;
    let range_ids: Vec<i64> = ranges.iter().map(|r| r.id).collect();
    let sets = mdb::assignment_sets_for_ranges(pool, &range_ids).await?;
    let set_ids: Vec<i64> = sets.iter().map(|s| s.id).collect();
    let assocs = mdb::assignment_set_assocs_for_sets(pool, &set_ids).await?;

    let mut asg_ids = vec![trig_id];
    if include_trends {
        for a in &assocs {
            if let Some(aid) = a.assignment_id {
                asg_ids.push(aid);
            }
        }
    }
    let asg_ids = uniq_i64(asg_ids);
    let all_subs = mdb::cr_stats_submissions(pool, course.id, &asg_ids, None).await?;
    let asgs_by_id = mdb::cr_stats_assignments(pool, course.id, &asg_ids).await?;
    let user_ids = uniq_i64(all_subs.iter().map(|s| s.user_id));
    let users_by_id = mdb::cr_stats_users(pool, &user_ids).await?;

    let trigger_subs: Vec<&mdb::CrStatsSubmissionRow> = all_subs
        .iter()
        .filter(|s| s.assignment_id == trig_id)
        .collect();

    let mut follow_on_by_user: HashMap<i64, Vec<&mdb::CrStatsSubmissionRow>> = HashMap::new();
    if include_trends && !trigger_subs.is_empty() && !set_ids.is_empty() {
        let sids = uniq_i64(trigger_subs.iter().map(|s| s.user_id));
        let cur_sets = mdb::cr_current_assignment_sets_for_students(pool, &sids, &set_ids).await?;
        let mut assocs_by_set: HashMap<i64, HashSet<i64>> = HashMap::new();
        for a in &assocs {
            if let (Some(sid), Some(aid)) = (a.assignment_set_id, a.assignment_id) {
                assocs_by_set.entry(sid).or_default().insert(aid);
            }
        }
        let mut user_prev_asgs: HashMap<i64, HashSet<i64>> = HashMap::new();
        for (uid, set_id) in cur_sets {
            if let Some(set_asgs) = assocs_by_set.get(&set_id) {
                user_prev_asgs.entry(uid).or_default().extend(set_asgs.iter().copied());
            }
        }
        for sub in &all_subs {
            if let Some(prev) = user_prev_asgs.get(&sub.user_id) {
                if prev.contains(&sub.assignment_id) {
                    follow_on_by_user.entry(sub.user_id).or_default().push(sub);
                }
            }
        }
    }

    let mut buckets: Vec<(mdb::ScoringRangeRow, Vec<Value>)> =
        ranges.iter().cloned().map(|sr| (sr, vec![])).collect();

    let fallback_avatar = if call.ctx.app.test_mode {
        "http://localhost/images/messages/avatar-50.png".to_string()
    } else {
        canvas_serializers::avatar::avatar_fallback_url(None, &call.origin)
    };

    for sub in &trigger_subs {
        let Some(asg) = asgs_by_id.get(&sub.assignment_id) else { continue };
        let Some(score) = cr_percent_from_points(sub.score, asg.points_possible) else { continue };
        let matching_ids = cr_matching_range_ids(&ranges, score);
        if matching_ids.is_empty() {
            continue;
        }
        let user_details = if asg.anonymous_grading {
            json!({ "name": "Anonymous User" })
        } else if let Some(u) = users_by_id.get(&sub.user_id) {
            let av = u
                .avatar_image_url
                .as_deref()
                .filter(|s| !s.is_empty() && u.avatar_state.as_deref() != Some("none"))
                .map(str::to_string)
                .unwrap_or_else(|| fallback_avatar.clone());
            json!({
                "id": u.id,
                "name": u.short_name.as_deref().or(u.name.as_deref()),
                "avatar_image_url": av,
            })
        } else {
            continue;
        };
        let mut stu_rec = Map::new();
        stu_rec.insert("score".into(), json!(score));
        stu_rec.insert("submission_id".into(), json!(sub.id));
        stu_rec.insert("user".into(), user_details);
        if include_trends {
            let new_scores: Vec<f64> = follow_on_by_user
                .get(&sub.user_id)
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter_map(|fs| {
                    let fa = asgs_by_id.get(&fs.assignment_id)?;
                    cr_percent_from_points(fs.score, fa.points_possible)
                })
                .collect();
            let trend = cr_compute_trend(Some(score), &new_scores);
            stu_rec.insert("trend".into(), trend.map_or(Value::Null, Into::into));
        }
        let rec_val = Value::Object(stu_rec);
        for (sr, studs) in &mut buckets {
            if matching_ids.contains(&sr.id) {
                studs.push(rec_val.clone());
            }
        }
    }

    let ranges_json: Vec<Value> = buckets
        .into_iter()
        .map(|(sr, studs)| {
            let size = studs.len();
            json!({
                "scoring_range": {
                    "id": sr.id,
                    "rule_id": sr.rule_id,
                    "lower_bound": opt_bound(sr.lower_bound),
                    "upper_bound": opt_bound(sr.upper_bound),
                    "position": sr.position,
                    "created_at": time(Some(sr.created_at)),
                    "updated_at": time(Some(sr.updated_at)),
                },
                "size": size,
                "students": studs,
            })
        })
        .collect();

    Ok(call.json(json!({
        "rule": cr_rule_as_json(&rule, course.root_account_id),
        "ranges": ranges_json,
        "enrolled": users_by_id.len(),
    })))
}

async fn stats_student_details_action(
    call: Call,
    raw_course: String,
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
    let Some(raw_trig) = call
        .params
        .get("trigger_assignment")
        .filter(|s| !s.is_empty())
    else {
        return Ok(bad_request_msg(&call, "trigger_assignment required"));
    };
    let trig_id = parse_id(raw_trig, "non-numeric trigger_assignment")?;

    let rules = mdb::conditional_release_rules_for_course(pool, course.id, Some(trig_id)).await?;
    let Some(rule) = rules.into_iter().next() else {
        return Ok(call.error(ApiError::NotFound));
    };

    let Some(raw_stu) = call.params.get("student_id").filter(|s| !s.is_empty()) else {
        return Ok(bad_request_msg(&call, "student_id required"));
    };
    let student_id = parse_id(raw_stu, "non-numeric student_id")?;

    if !mdb::cr_student_assigned_to_assignment(pool, course.id, trig_id, student_id).await? {
        return Ok(bad_request_msg(&call, "student not assigned to assignment"));
    }

    let ranges = mdb::scoring_ranges_for_rules(pool, &[rule.id]).await?;
    let range_ids: Vec<i64> = ranges.iter().map(|r| r.id).collect();
    let sets = mdb::assignment_sets_for_ranges(pool, &range_ids).await?;
    let set_ids: Vec<i64> = sets.iter().map(|s| s.id).collect();
    let cur_sets = mdb::cr_current_assignment_sets_for_students(pool, &[student_id], &set_ids).await?;
    let follow_on_ids: Vec<i64> = if let Some((_, set_id)) = cur_sets.first() {
        mdb::assignment_set_assocs_for_sets(pool, &[*set_id])
            .await?
            .into_iter()
            .filter_map(|a| a.assignment_id)
            .collect()
    } else {
        vec![]
    };

    let mut possible_ids = follow_on_ids.clone();
    possible_ids.push(trig_id);
    let possible_ids = uniq_i64(possible_ids);

    let subs = mdb::cr_stats_submissions(pool, course.id, &possible_ids, Some(student_id)).await?;
    let subs_by_asg: HashMap<i64, mdb::CrStatsSubmissionRow> =
        subs.into_iter().map(|s| (s.assignment_id, s)).collect();
    let asgs_by_id = mdb::cr_stats_assignments(pool, course.id, &possible_ids).await?;

    let build_detail = |asg: &mdb::CrStatsAssignmentRow,
                        sub: Option<&mdb::CrStatsSubmissionRow>,
                        trend_score: Option<f64>|
     -> Value {
        let score = sub.and_then(|s| cr_percent_from_points(s.score, asg.points_possible));
        let stypes: Vec<String> = asg
            .submission_types
            .as_deref()
            .unwrap_or("")
            .split(',')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let mut detail = Map::new();
        detail.insert(
            "assignment".into(),
            json!({
                "id": asg.id,
                "course_id": asg.context_id,
                "name": asg.title,
                "submission_types": stypes,
                "grading_type": asg.grading_type,
            }),
        );
        detail.insert("score".into(), score.map_or(Value::Null, |v| json!(v)));
        if let Some(s) = sub {
            detail.insert(
                "submission".into(),
                json!({
                    "id": s.id,
                    "score": s.score,
                    "grade": s.grade,
                    "submitted_at": time(s.submitted_at),
                }),
            );
        }
        if let Some(ts) = trend_score {
            let new_arr: Vec<f64> = score.into_iter().collect();
            let tr = cr_compute_trend(Some(ts), &new_arr);
            detail.insert("trend".into(), tr.map_or(Value::Null, Into::into));
        }
        Value::Object(detail)
    };

    let Some(trig_asg) = asgs_by_id.get(&trig_id) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let trig_sub = subs_by_asg.get(&trig_id);
    let trig_score = trig_sub.and_then(|s| cr_percent_from_points(s.score, trig_asg.points_possible));

    let follow_on_json: Vec<Value> = follow_on_ids
        .iter()
        .filter_map(|aid| {
            let a = asgs_by_id.get(aid)?;
            Some(build_detail(a, subs_by_asg.get(aid), trig_score))
        })
        .collect();

    Ok(call.json(json!({
        "rule": cr_rule_as_json(&rule, course.root_account_id),
        "trigger_assignment": build_detail(trig_asg, trig_sub, None),
        "follow_on_assignments": follow_on_json,
    })))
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
    match b {
        Some(f) => serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        None => Value::Null,
    }
}
