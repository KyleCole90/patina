//! `GET /courses/:course_id/course_pacing` (`CoursePacesController#index` HTML).

use std::collections::HashMap;

use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::pacing_rows::{self as db, CoursePaceRow};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows, View};
use serde_json::{Map, Value, json};

use super::presenter::{
    CourseDateRange, PaceModel, TagBundle, applied_pace_json, blackout_date_json, calendar_event_json,
    course_pace_json, fmt_opt_time, pace_context_json,
};
use super::{GRANULAR_MANAGE_COURSE_CONTENT, resolve_load_and_run_progress};
use crate::api::Fallback;
use crate::page::{self, CourseShell, Crumb, Owner, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

pub async fn course_pacing_page(mut req: Req, raw_course: String) -> Result<Response, Fallback> {
    let course_id: i64 = raw_course.parse().map_err(|_| Fallback("non-numeric id"))?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let extra_rights: &[&'static str] = &[
        "manage_course_content_add",
        "manage_course_content_edit",
        "manage_course_content_delete",
        "manage_assignments_add",
        "manage_assignments_edit",
        "manage_assignments_delete",
        "manage_grades",
        "read_grades",
        "manage",
        "moderate_forum",
        "read_as_admin",
    ];
    let ctx = CourseShell::load(&req, &shell, course_id, extra_rights).await?;
    let pool = req.ctx.app.db.default_pool();

    let course = db::find_course(pool, course_id).await?.ok_or(Fallback("course row"))?;
    let settings = Settings::parse(course.settings.as_deref());
    if !settings.truthy("enable_course_paces") {
        return Err(Fallback("course pacing disabled (HTML 404)"));
    }
    if !GRANULAR_MANAGE_COURSE_CONTENT.iter().any(|r| ctx.can(r)) {
        return Err(Fallback("not authorized (HTML)"));
    }
    let blueprint = db::blueprint_status(pool, course_id).await?;

    let term = db::find_term(pool, course.enrollment_term_id)
        .await?
        .ok_or(Fallback("enrollment term"))?;
    if db::course_has_grading_periods(pool, course_id, term.grading_period_group_id).await? {
        return Err(Fallback("course has grading periods"));
    }

    let chain = db::account_chain(pool, course.account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    if db::has_assignment_menu_or_post_grades_tools(pool, course_id, &account_ids).await? {
        return Err(Fallback("assignment menu or post_grades LTI tool"));
    }

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let course_target = Target::load(&fenv, ContextRef::Course(course_id))
        .await?
        .ok_or(Fallback("course flag target"))?;
    let account_target = Target::load(&fenv, ContextRef::Account(course.account_id))
        .await?
        .ok_or(Fallback("account flag target"))?;

    // ConditionalRelease::Service.enabled_in_context?
    if fenv.feature_enabled(&course_target, "conditional_release").await? {
        return Err(Fallback("conditional_release enabled"));
    }

    let post_grades_flag = fenv.feature_enabled(&course_target, "post_grades").await?;
    let discussion_checkpoints = fenv.feature_enabled(&account_target, "discussion_checkpoints").await?;
    let peer_review_a2 = ctx.can("participate_as_student")
        && fenv.feature_enabled(&course_target, "assignments_2_student").await?;
    let peer_review_alloc = fenv.feature_enabled(&course_target, "peer_review_allocation_and_grading").await?;
    let skip_selected_days = shell.flag(Owner::Root, "course_paces_skip_selected_days");
    let mastery_paths = shell.flag(Owner::Root, "course_pace_pacing_with_mastery_paths");

    let now = req.ctx.clock.now_naive();
    let me = shell.user.id;

    // 1. Load primary pace or build unsaved default pace
    let all_paces = db::course_paces_not_deleted(pool, course_id).await?;
    let primary_row = all_paces
        .iter()
        .find(|p| p.course_section_id.is_none() && p.user_id.is_none())
        .cloned();
    let pace_model = match &primary_row {
        Some(row) => {
            let items = db::pace_module_items(pool, row.id).await?;
            PaceModel::from_row(row, items)
        }
        None => {
            let tags = db::course_context_module_tags(pool, course_id).await?;
            let order: Vec<i64> = tags.iter().map(|t| t.id).collect();
            let bundle = TagBundle::load(pool, tags).await?;
            let assignable: Vec<i64> = order
                .into_iter()
                .filter(|id| bundle.assignment_ids.contains_key(id))
                .collect();
            PaceModel::new_unsaved(course_id, None, None, assignable)
        }
    };

    let progress = match primary_row.as_ref() {
        Some(p) => resolve_load_and_run_progress(pool, p.id, &shell.base_url, now).await?,
        None => None,
    };

    // 2. Load COURSE JSON via canvas_serializers
    let need = Need {
        course: Some(course_id),
        course_json: vec![course_id],
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, shell.root.id).await?;
    let mut gscope = rows.policy_scope(Some(me), shell.root.id);
    gscope.accounts.extend([AccountId(shell.site_admin), AccountId(shell.root.id)]);
    let mut facts = load_groups(pool, &gscope).await?;
    let assignment_ids = db::course_assignment_ids(pool, course_id).await?;
    if !assignment_ids.is_empty() {
        load_coursework(pool, &mut facts, &CourseworkScope { assignments: assignment_ids.clone(), ..Default::default() })
            .await?;
    }
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let (course_json_map, by_assignment_id) = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            let v = View {
                p: &p,
                rows: &rows,
                viewer: Some(me),
                domain_root: shell.root.id,
                origin: &shell.base_url,
            };
            let cj = v.course_json(&CourseArgs {
                course: course_id,
                includes: &[],
                enrollments: None,
                prefer_friendly_name: false,
            });
            let mut by_a = Map::new();
            for &aid in &assignment_ids {
                if let Some(a) = facts.coursework.assignments.get(&aid) {
                    let mut m = Map::new();
                    m.insert("update".into(), json!(p.grants(a, Some(UserId(me)), "update")));
                    m.insert("delete".into(), json!(p.grants(a, Some(UserId(me)), "delete")));
                    m.insert("manage_assign_to".into(), json!(p.grants(a, Some(UserId(me)), "manage_assign_to")));
                    by_a.insert(aid.to_string(), Value::Object(m));
                }
            }
            (cj, by_a)
        })
        .await?;
    let mut course_json_obj = course_json_map.map_err(|u| Fallback(u.0))?;
    // In test mode, Rails sets Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"
    if req.ctx.app.test_mode
        && course.time_zone.is_none()
        && chain.last().and_then(|a| a.default_time_zone.as_deref()).is_none()
    {
        course_json_obj.insert("time_zone".into(), json!("Etc/UTC"));
    }

    // 3. Build `set_js_assignment_data` ENV + prefetch_xhr
    let mut permissions = Map::new();
    permissions.insert("manage_assignments_add".into(), json!(ctx.can("manage_assignments_add")));
    permissions.insert("manage_assignments_edit".into(), json!(ctx.can("manage_assignments_edit")));
    permissions.insert("manage_assignments_delete".into(), json!(ctx.can("manage_assignments_delete")));
    permissions.insert("manage_grades".into(), json!(ctx.can("manage_grades")));
    permissions.insert("read_grades".into(), json!(ctx.can("read_grades")));
    permissions.insert("manage".into(), json!(ctx.can("manage_assignments_edit")));
    permissions.insert("moderate_forum".into(), json!(ctx.can("moderate_forum")));
    permissions.insert("manage_course".into(), json!(ctx.can("manage")));
    permissions.insert("by_assignment_id".into(), Value::Object(by_assignment_id));

    let (has_been_observer, observed_student_ids) = db::observer_info(pool, course_id, me).await?;
    let can_manage_assignments = ctx.can("manage_assignments_edit");
    let prefetch_url = build_assignment_groups_prefetch_url(
        &shell.base_url,
        course_id,
        discussion_checkpoints,
        can_manage_assignments,
        has_been_observer,
        peer_review_a2,
        peer_review_alloc,
    );
    let prefetches = build_prefetch_script("assignment_groups_url", &prefetch_url);

    let date_range = CourseDateRange::compute(&course, &term).to_json();
    let mut env = Map::new();
    env.insert("COURSE_ID".into(), json!(course_id.to_string()));
    env.insert(
        "URLS".into(),
        json!({
            "new_assignment_url": format!("{}/courses/{course_id}/assignments/new", shell.base_url),
            "new_quiz_url": format!("/courses/{course_id}/quizzes/new"),
            "course_url": format!("{}/api/v1/courses/{course_id}", shell.base_url),
            "sort_url": format!("{}/courses/{course_id}/assignment_groups/reorder", shell.base_url),
            "assignment_sort_base_url": format!("{}/courses/{course_id}/assignment_groups", shell.base_url),
            "context_modules_url": format!("/api/v1/courses/{course_id}/modules"),
            "course_student_submissions_url": format!("{}/api/v1/courses/{course_id}/students/submissions", shell.base_url),
        }),
    );
    env.insert("POST_TO_SIS".into(), json!(post_grades_flag));
    env.insert("PERMISSIONS".into(), Value::Object(permissions));
    env.insert("HAS_GRADING_PERIODS".into(), json!(false));
    env.insert("VALID_DATE_RANGE".into(), date_range.clone());
    env.insert("assignment_menu_tools".into(), json!([]));
    env.insert("assignment_index_menu_tools".into(), json!([]));
    env.insert("assignment_group_menu_tools".into(), json!([]));
    env.insert("discussion_topic_menu_tools".into(), json!([]));
    env.insert("quiz_menu_tools".into(), json!([]));
    env.insert("current_user_has_been_observer_in_this_course".into(), json!(has_been_observer));
    env.insert("observed_student_ids".into(), json!(observed_student_ids));
    env.insert(
        "apply_assignment_group_weights".into(),
        json!(course.group_weighting_scheme.as_deref() == Some("percent")),
    );
    env.insert("DISCUSSION_CHECKPOINTS_ENABLED".into(), json!(discussion_checkpoints));

    // 4. Load blackout dates, calendar event blackout dates, enrollments, sections, paces_publishing
    let blackout_dates: Vec<Value> = db::course_blackout_dates(pool, course_id)
        .await?
        .iter()
        .map(blackout_date_json)
        .collect();
    let mut context_codes: Vec<String> = account_ids.iter().map(|id| format!("account_{id}")).collect();
    context_codes.push(format!("course_{course_id}"));
    let cal_blackout_dates: Vec<Value> = db::calendar_event_blackout_dates(pool, &context_codes)
        .await?
        .iter()
        .map(calendar_event_json)
        .collect();

    let raw_enrollments = db::index_student_enrollments(pool, course_id).await?;
    let mut enrollments_map = Map::new();
    for e in &raw_enrollments {
        if e.avatar_image_url.is_some() {
            return Err(Fallback("student avatar_image_url"));
        }
        let mut obj = Map::new();
        obj.insert("id".into(), json!(e.id));
        obj.insert("user_id".into(), json!(e.user_id));
        obj.insert("course_id".into(), json!(e.course_id));
        obj.insert("section_id".into(), json!(e.course_section_id));
        obj.insert("full_name".into(), json!(e.user_name));
        obj.insert("sortable_name".into(), json!(e.user_sortable_name));
        obj.insert("start_at".into(), fmt_opt_time(e.start_at));
        obj.insert("avatar_url".into(), Value::Null);
        enrollments_map.insert(e.id.to_string(), Value::Object(obj));
    }

    let raw_sections = db::active_course_sections(pool, course_id).await?;
    let mut sections_map = Map::new();
    for s in &raw_sections {
        let mut obj = Map::new();
        obj.insert("id".into(), json!(s.id));
        obj.insert("course_id".into(), json!(s.course_id));
        obj.insert("name".into(), json!(s.name));
        obj.insert("start_at".into(), fmt_opt_time(s.start_at));
        obj.insert("end_at".into(), fmt_opt_time(s.end_at));
        sections_map.insert(s.id.to_string(), Value::Object(obj));
    }

    let pace_json = course_pace_json(
        pool,
        &pace_model,
        &course,
        &term,
        &all_paces,
        skip_selected_days,
        mastery_paths,
        now,
    )
    .await?;

    let paces_publishing = load_paces_publishing(pool, &course, &all_paces).await?;

    env.insert("BLACKOUT_DATES".into(), Value::Array(blackout_dates));
    env.insert("CALENDAR_EVENT_BLACKOUT_DATES".into(), Value::Array(cal_blackout_dates));
    env.insert("COURSE".into(), Value::Object(course_json_obj));
    env.insert("ENROLLMENTS".into(), Value::Object(enrollments_map));
    env.insert("SECTIONS".into(), Value::Object(sections_map));
    env.insert("COURSE_ID".into(), json!(course_id));
    env.insert("COURSE_PACE_ID".into(), json!(pace_model.id));
    env.insert("COURSE_PACE".into(), pace_json);
    env.insert("COURSE_PACE_PROGRESS".into(), progress.unwrap_or(Value::Null));
    env.insert("VALID_DATE_RANGE".into(), date_range);
    let master_course_data =
        master_course_data(pool, &ctx, course_id, blueprint, primary_row.as_ref()).await?;
    env.insert("MASTER_COURSE_DATA".into(), master_course_data);
    env.insert("IS_MASQUERADING".into(), Value::Null);
    env.insert("PACES_PUBLISHING".into(), Value::Array(paces_publishing));
    env.insert("CONTEXT_URL_ROOT".into(), json!(format!("/courses/{course_id}")));

    let l = shell.locale.as_str();
    let pacing_label = crate::i18n::t_inferred(l, "Course Pacing", &[]);
    let page = ctx.page(Page {
        title: Some(pacing_label.clone()),
        js_bundles: vec!["course_paces"],
        css_bundles: vec!["course_paces"],
        env,
        crumbs: vec![Crumb::text(pacing_label)],
        active_tab: Some("course_paces"),
        context_in_env: true,
        content: r#"<div id="course_paces"></div>"#.into(),
        prefetches,
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `CoursePacesController#paces_publishing`.
async fn load_paces_publishing(
    pool: &canvas_db::PgPool,
    course: &db::CourseRow,
    all_paces: &[CoursePaceRow],
) -> Result<Vec<Value>, Fallback> {
    let pace_ids: Vec<i64> = all_paces.iter().map(|p| p.id).collect();
    let pending = db::pending_publish_progresses(pool, &pace_ids).await?;
    if pending.is_empty() {
        return Ok(vec![]);
    }
    let paces_by_id: HashMap<i64, &CoursePaceRow> = all_paces.iter().map(|p| (p.id, p)).collect();
    let duration_sums: HashMap<i64, i64> = db::pace_duration_sums(pool, &pace_ids).await?.into_iter().collect();

    let mut sec_ids: Vec<i64> = all_paces.iter().filter_map(|p| p.course_section_id).collect();
    sec_ids.sort_unstable();
    sec_ids.dedup();
    let sections_by_id: HashMap<i64, db::SectionRow> =
        db::find_sections(pool, &sec_ids).await?.into_iter().map(|s| (s.id, s)).collect();
    let sec_names: HashMap<i64, String> = sections_by_id.iter().map(|(&id, s)| (id, s.name.clone())).collect();
    let mut user_ids: Vec<i64> = all_paces.iter().filter_map(|p| p.user_id).collect();
    user_ids.sort_unstable();
    user_ids.dedup();
    let user_names: HashMap<i64, Option<String>> = db::user_names(pool, &user_ids).await?.into_iter().collect();

    let mut out = Vec::new();
    for prog in pending {
        let Some(pace) = paces_by_id.get(&prog.context_id).copied() else {
            continue;
        };
        if pace.workflow_state != "active" {
            continue;
        }
        let pc_json = if let Some(sid) = pace.course_section_id {
            let Some(sec) = sections_by_id.get(&sid) else {
                db::delete_progress(pool, prog.id).await?;
                continue;
            };
            let counts: HashMap<i64, i64> = db::section_student_enrollments_counts(pool, &[sid]).await?.into_iter().collect();
            let applied = applied_pace_json(pace, course, &sec_names, &user_names, &duration_sums);
            pace_context_json(
                Some(&sec.name),
                "CourseSection",
                sec.id,
                None,
                Some(counts.get(&sid).copied().unwrap_or(0)),
                Some(applied),
                None,
            )
        } else if let Some(uid) = pace.user_id {
            let Some(enr) = db::latest_active_student_enrollment(pool, course.id, uid).await? else {
                db::delete_progress(pool, prog.id).await?;
                continue;
            };
            let applied = applied_pace_json(pace, course, &sec_names, &user_names, &duration_sums);
            let name = user_names.get(&uid).and_then(|n| n.as_deref());
            pace_context_json(
                name,
                "StudentEnrollment",
                enr.id,
                None,
                None,
                Some(applied),
                Some(true),
            )
        } else {
            let sec_count = db::all_sections_count(pool, course.id).await?;
            let stu_count = db::course_student_enrollments_count(pool, course.id).await?;
            let applied = applied_pace_json(pace, course, &sec_names, &user_names, &duration_sums);
            pace_context_json(
                course.name.as_deref(),
                "Course",
                course.id,
                Some(sec_count),
                Some(stu_count),
                Some(applied),
                None,
            )
        };
        let mut entry = Map::new();
        entry.insert("pace_context".into(), pc_json);
        entry.insert("progress_context_id".into(), json!(prog.context_id));
        out.push(Value::Object(entry));
    }
    Ok(out)
}

fn build_assignment_groups_prefetch_url(
    base_url: &str,
    course_id: i64,
    checkpoints: bool,
    manage: bool,
    observer: bool,
    peer_reviews_a2: bool,
    peer_review_alloc: bool,
) -> String {
    let mut includes = vec!["assignments", "discussion_topic"];
    if checkpoints {
        includes.push("checkpoints");
    }
    if manage || observer {
        includes.push("all_dates");
    }
    if manage {
        includes.push("module_ids");
    }
    if peer_reviews_a2 {
        includes.push("assessment_requests");
    }
    if peer_review_alloc {
        includes.push("peer_review");
    }
    // Rails `to_query` sorts keys alphabetically:
    // exclude_assignment_submission_types[], exclude_response_fields[], include[], override_assignment_dates, per_page
    let mut parts = vec![
        "exclude_assignment_submission_types%5B%5D=wiki_page".to_string(),
        "exclude_response_fields%5B%5D=description".to_string(),
        "exclude_response_fields%5B%5D=rubric".to_string(),
    ];
    for inc in includes {
        parts.push(format!("include%5B%5D={inc}"));
    }
    parts.push(format!("override_assignment_dates={}", !manage));
    parts.push("per_page=50".to_string());
    format!("{base_url}/api/v1/courses/{course_id}/assignment_groups?{}", parts.join("&"))
}

fn build_prefetch_script(id: &str, url: &str) -> String {
    let id_json = serde_json::to_string(id).expect("string");
    let url_json = serde_json::to_string(url)
        .expect("string")
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e");
    let opts_json = r#"{"credentials":"same-origin","headers":{"Accept":"application/json+canvas-string-ids, application/json","X-Requested-With":"XMLHttpRequest"}}"#;
    format!(
        "<script>\n//<![CDATA[\n(window.prefetched_xhrs = (window.prefetched_xhrs || {{}}))[{id_json}] = fetch({url_json}, {opts_json})\n//]]>\n</script>"
    )
}

/// `setup_master_course_restrictions([@course_pace], @context)` and
/// `@course_pace.master_course_api_restriction_data(status)` (plus
/// `default_restrictions` on the master side).
async fn master_course_data(
    pool: &canvas_db::PgPool,
    ctx: &CourseShell,
    course_id: i64,
    (is_master, is_child): (bool, bool),
    pace: Option<&CoursePaceRow>,
) -> Result<Value, Fallback> {
    use canvas_db::discussions_store as mc;
    if !(is_master || is_child) || !ctx.can("read_as_admin") {
        return Ok(Value::Null);
    }
    let mut hash = Map::new();
    if is_master {
        // `full_template_for(@context).default_restrictions_for` raises on nil
        let tpl = mc::find_full_master_template(pool, course_id)
            .await?
            .ok_or(Fallback("blueprint course without full template"))?;
        // preloaded: `{}` when the pace has no tag
        let restrictions = match pace {
            Some(p) => match mc::master_content_tag_restrictions_by_content(pool, tpl.id, "CoursePace", &[p.id])
                .await?
                .into_iter()
                .next()
            {
                Some((_, raw)) => restriction_hash(raw.as_deref())?,
                None => Map::new(),
            },
            None => Map::new(),
        };
        let is_restricted = restrictions.values().any(truthy);
        hash.insert("is_master_course_master_content".into(), json!(true));
        hash.insert("restricted_by_master_course".into(), json!(is_restricted));
        if is_restricted {
            hash.insert("master_course_restrictions".into(), Value::Object(restrictions));
        }
        let defaults = if tpl.use_default_restrictions_by_type {
            let by_type = restriction_hash_raw(tpl.default_restrictions_by_type.as_deref())?;
            match by_type.get("CoursePace") {
                None | Some(Value::Null) => Map::new(),
                Some(Value::Object(m)) => m.clone(),
                Some(_) => return Err(Fallback("blueprint default_restrictions_by_type shape")),
            }
        } else {
            restriction_hash(tpl.default_restrictions.as_deref())?
        };
        hash.insert("default_restrictions".into(), Value::Object(defaults));
    } else if let Some(mid) = pace
        .and_then(|p| p.migration_id.as_deref())
        .filter(|m| m.starts_with("mastercourse_"))
    {
        let restrictions = match mc::child_content_restrictions_by_migration_ids(pool, &[mid.to_string()])
            .await?
            .into_iter()
            .next()
        {
            Some((_, raw)) => restriction_hash(raw.as_deref())?,
            None => Map::new(),
        };
        // `editing_restricted?(:any)` over CoursePace's restrict_columns
        let is_restricted = !restrictions.is_empty()
            && (restrictions.get("all").is_some_and(truthy)
                || ["content", "state", "settings"]
                    .iter()
                    .any(|k| restrictions.get(*k).is_some_and(truthy)));
        hash.insert("is_master_course_child_content".into(), json!(true));
        hash.insert("restricted_by_master_course".into(), json!(is_restricted));
        if is_restricted {
            hash.insert("master_course_restrictions".into(), Value::Object(restrictions));
        }
    }
    Ok(Value::Object(hash))
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

/// A serialized restrictions hash of scalar values.
fn restriction_hash(raw: Option<&str>) -> Result<Map<String, Value>, Fallback> {
    let m = restriction_hash_raw(raw)?;
    if m.values().any(|v| v.is_object()) {
        return Err(Fallback("blueprint restrictions shape"));
    }
    Ok(m)
}

fn restriction_hash_raw(raw: Option<&str>) -> Result<Map<String, Value>, Fallback> {
    use canvas_core::yaml::Value as Y;
    fn conv(v: Y) -> Result<Value, Fallback> {
        Ok(match v {
            Y::Nil => Value::Null,
            Y::Bool(b) => Value::Bool(b),
            Y::Int(i) => json!(i),
            Y::Str(s) | Y::Symbol(s) => Value::String(s),
            Y::Hash(e) | Y::HashWithIndifferentAccess(e) => Value::Object(entries(e)?),
            _ => return Err(Fallback("blueprint restrictions value")),
        })
    }
    fn entries(e: Vec<(Y, Y)>) -> Result<Map<String, Value>, Fallback> {
        let mut out = Map::new();
        for (k, v) in e {
            let (Y::Str(k) | Y::Symbol(k)) = k else {
                return Err(Fallback("blueprint restrictions key"));
            };
            out.insert(k, conv(v)?);
        }
        Ok(out)
    }
    let Some(raw) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(Map::new());
    };
    match canvas_core::yaml::decode(raw).map_err(|_| Fallback("blueprint restrictions yaml"))? {
        Y::Nil => Ok(Map::new()),
        Y::Hash(e) | Y::HashWithIndifferentAccess(e) => entries(e),
        _ => Err(Fallback("blueprint restrictions yaml")),
    }
}
