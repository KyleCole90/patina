//! HTML pages for the `gradebook` route group:
//! - `GET /courses/{course_id}/gradebook` (`gradebooks#show` — 993 reqs)
//! - `GET /courses/{course_id}/gradebook/history` (`gradebooks#history` — 17 reqs)
//! - `GET /courses/{course_id}/grades` (`gradebooks#grade_summary` — teacher redirect / fallback)
//! - `GET /courses/{course_id}/gradebook_uploads/new` & `GET /courses/{course_id}/gradebook_uploads` (36 reqs)

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::feature_flags::ContextRef;
use canvas_db::gradebook_rows::{
    self as db, CustomGradeStatusRow, GradingPeriodGroupRow, GradingPeriodRow, GradingStandardRow,
    LatePolicyRow, VisibleSectionRow,
};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::facts::Settings;
use serde_json::{Map, Value, json};

use super::custom_columns::custom_column_json;
use super::{
    PrefSubKey, course_is_completed, get_gradebook_settings_map, get_user_preference, global_id,
    json_to_yaml, progress_json, set_user_preference, yaml_to_json,
};
use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::{
    account_inherited_bool, insert_student_context_cards_js_env, insert_tutorial_js_env,
};
use crate::page::rce::ToolContext;
use crate::page::{self, CourseShell, Crumb, Owner, Page, Req, Shell};
use crate::redirect::{found, html_escape};

const DEFAULT_GRADING_SCHEME: &[(&str, f64)] = &[
    ("A", 0.94),
    ("A-", 0.9),
    ("B+", 0.87),
    ("B", 0.84),
    ("B-", 0.8),
    ("C+", 0.77),
    ("C", 0.74),
    ("C-", 0.7),
    ("D+", 0.67),
    ("D", 0.64),
    ("D-", 0.61),
    ("F", 0.0),
];

const SHOW_RIGHTS: &[&'static str] = &[
    "read",
    "manage",
    "manage_grades",
    "view_all_grades",
    "read_roster",
    "read_as_admin",
    "manage_students",
    "allow_course_admin_actions",
    "manage_tags_add",
    "manage_tags_edit",
    "manage_tags_delete",
    "proxy_assignment_submission",
    "read_sis",
    "manage_sis",
];

// ---------------------------------------------------------------------------
// GET /courses/{course_id}/gradebook (`gradebooks#show`)
// ---------------------------------------------------------------------------

pub async fn gradebook_show(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    headers: axum::http::HeaderMap,
    req: Request,
) -> Response {
    if crate::api::format::segment(&course_id).is_err() {
        return crate::api::format::no_route(&app, req).await;
    }
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| handle_gradebook_show(req, course_id, headers)).await
}

pub(crate) fn masked_csrf(token: &canvas_core::csrf::Raw) -> String {
    let mut pad = [0u8; 32];
    let _ = getrandom::fill(&mut pad);
    canvas_core::csrf::mask(token, pad)
}

fn prefetch_xhr_tag(url: &str, id: &str) -> String {
    let id_json = serde_json::to_string(id).unwrap_or_default();
    let url_json = serde_json::to_string(url).unwrap_or_default();
    format!(
        "<script>\n//<![CDATA[\n(window.prefetched_xhrs = (window.prefetched_xhrs || {{}}))[{id_json}] = fetch({url_json}, {{\"credentials\":\"same-origin\",\"headers\":{{\"Accept\":\"application/json+canvas-string-ids, application/json\",\"X-Requested-With\":\"XMLHttpRequest\"}}}})\n//]]>\n</script>"
    )
}

fn course_setting_bool(settings: &Settings, key: &str) -> bool {
    settings.truthy(key)
}

fn course_setting_str<'a>(settings: &'a Settings, key: &str) -> Option<&'a str> {
    settings.get(key).and_then(|v| v.as_str())
}

fn parse_standard_data_json(raw: Option<&str>, version: Option<i32>) -> Result<Value, Fallback> {
    let raw = raw.unwrap_or("");
    if raw.trim().is_empty() {
        return Ok(Value::Array(vec![]));
    }
    let val = crate::api::raised::yaml(raw)?;
    let arr = match val.as_array() {
        Some(a) => a,
        None => {
            return Err(Fallback::raised(
                "ActiveRecord::SerializationTypeMismatch",
                "Attribute was supposed to be a Array".into(),
            ));
        }
    };
    let scale = if version == Some(1) { 0.01 } else { 1.0 };
    let mut out = Vec::with_capacity(arr.len());
    for row in arr {
        let Some(pair) = row.as_array() else {
            return Err(Fallback::raised("NoMethodError", "undefined method '[]'".into()));
        };
        if pair.len() < 2 {
            return Err(Fallback::raised("NoMethodError", "grading standard pair too short".into()));
        }
        let name = match &pair[0] {
            Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
            Yaml::Int(n) => n.to_string(),
            _ => String::new(),
        };
        let num = match &pair[1] {
            Yaml::Int(n) => {
                if version == Some(1) {
                    json!((*n as f64) * scale)
                } else {
                    json!(n)
                }
            }
            Yaml::Float(f) => json!(f * scale),
            Yaml::BigDecimal(s) => {
                let v = yaml::parse_bigdecimal(s).unwrap_or(0.0);
                json!(v * scale)
            }
            Yaml::Str(s) => json!(s.trim().parse::<f64>().unwrap_or(0.0) * scale),
            _ => json!(0.0),
        };
        out.push(json!([name, num]));
    }
    Ok(Value::Array(out))
}

fn default_standard_data_json() -> Value {
    Value::Array(
        DEFAULT_GRADING_SCHEME
            .iter()
            .map(|(n, v)| json!([n, v]))
            .collect(),
    )
}

fn grading_standard_as_json(row: &GradingStandardRow) -> Result<Value, Fallback> {
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    let data = parse_standard_data_json(row.data.as_deref(), row.version)?;
    Ok(json!({
        "id": row.id,
        "title": row.title,
        "data": data,
        "context_id": row.context_id,
        "context_type": row.context_type,
        "created_at": t(row.created_at),
        "updated_at": t(row.updated_at),
        "user_id": row.user_id,
        "usage_count": row.usage_count,
        "context_code": row.context_code,
        "workflow_state": row.workflow_state,
        "migration_id": row.migration_id,
        "version": row.version,
        "root_account_id": row.root_account_id,
        "points_based": row.points_based,
        "scaling_factor": row.scaling_factor,
    }))
}

fn late_policy_as_json(lp: &LatePolicyRow) -> Value {
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    json!({
        "id": lp.id,
        "course_id": lp.course_id,
        "missing_submission_deduction_enabled": lp.missing_submission_deduction_enabled,
        "missing_submission_deduction": lp.missing_submission_deduction,
        "late_submission_deduction_enabled": lp.late_submission_deduction_enabled,
        "late_submission_deduction": lp.late_submission_deduction,
        "late_submission_interval": lp.late_submission_interval,
        "late_submission_minimum_percent_enabled": lp.late_submission_minimum_percent_enabled,
        "late_submission_minimum_percent": lp.late_submission_minimum_percent,
        "created_at": t(lp.created_at),
        "updated_at": t(lp.updated_at),
        "root_account_id": lp.root_account_id,
    })
}

pub(crate) fn custom_grade_status_as_json(s: &CustomGradeStatusRow) -> Value {
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    json!({
        "id": s.id,
        "color": s.color,
        "name": s.name,
        "workflow_state": s.workflow_state,
        "root_account_id": s.root_account_id,
        "created_by_id": s.created_by_id,
        "deleted_by_id": s.deleted_by_id,
        "created_at": t(s.created_at),
        "updated_at": t(s.updated_at),
        "applies_to_submissions": s.applies_to_submissions,
        "applies_to_final_grade": s.applies_to_final_grade,
        "allow_final_grade_value": s.allow_final_grade_value,
        "icon": s.icon,
    })
}

fn period_json(
    p: &GradingPeriodRow,
    can_read: bool,
    can_manage: bool,
    can_create: bool,
    is_last: bool,
    now: chrono::NaiveDateTime,
) -> Result<Value, Fallback> {
    let close = p.close_date.unwrap_or(p.end_date);
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    Ok(json!({
        "id": p.id.to_string(),
        "title": p.title,
        "start_date": t(p.start_date),
        "end_date": t(p.end_date),
        "close_date": t(close),
        "weight": p.weight,
        "is_last": is_last,
        "is_closed": now > close,
        "permissions": {
            "read": can_read,
            "create": can_create,
            "update": can_manage,
            "delete": can_manage,
        },
    }))
}

fn grading_period_group_json(
    g: &GradingPeriodGroupRow,
    periods: Vec<Value>,
) -> Value {
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    json!({
        "id": g.id,
        "course_id": g.course_id,
        "account_id": g.account_id,
        "created_at": t(g.created_at),
        "updated_at": t(g.updated_at),
        "workflow_state": g.workflow_state,
        "title": g.title,
        "weighted": g.weighted,
        "display_totals_for_all_grading_periods": g.display_totals_for_all_grading_periods,
        "root_account_id": g.root_account_id,
        "grading_periods": periods,
    })
}

/// `section_json(section, user, session, [], allow_sis_ids: true)`: the
/// `as_json(only:)` columns in table order, the SIS ids, and `sis_import_id`
/// for a user who can manage SIS.
fn section_json(s: &VisibleSectionRow, course_sis_id: Option<&str>, manage_sis: bool) -> Value {
    let opt_t = |d: Option<chrono::NaiveDateTime>| d.map(|dt| crate::api::json::time(dt.and_utc()));
    let mut m = Map::new();
    m.insert("id".into(), json!(s.id));
    m.insert("name".into(), json!(s.name));
    m.insert("course_id".into(), json!(s.course_id));
    m.insert("nonxlist_course_id".into(), json!(s.nonxlist_course_id));
    m.insert("start_at".into(), json!(opt_t(s.start_at)));
    m.insert("end_at".into(), json!(opt_t(s.end_at)));
    m.insert(
        "restrict_enrollments_to_section_dates".into(),
        json!(s.restrict_enrollments_to_section_dates),
    );
    m.insert("created_at".into(), json!(crate::api::json::time(s.created_at.and_utc())));
    m.insert("sis_section_id".into(), json!(s.sis_source_id));
    m.insert("sis_course_id".into(), json!(course_sis_id));
    m.insert("integration_id".into(), json!(s.integration_id));
    if manage_sis {
        m.insert("sis_import_id".into(), json!(s.sis_batch_id));
    }
    Value::Object(m)
}

pub(crate) async fn flag_on(fenv: &FlagEnv<'_>, target_ref: ContextRef, flag: &str) -> Result<bool, Fallback> {
    let Some(t) = Target::load(fenv, target_ref)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(false);
    };
    fenv.feature_enabled(&t, flag)
        .await
        .map_err(crate::api::raised::db_err)
}

pub(crate) async fn restrict_quantitative_data(
    pool: &canvas_db::PgPool,
    fenv: &FlagEnv<'_>,
    registry: &canvas_flags::Registry,
    course_settings: &Settings,
    root_account_id: i64,
    account_id: i64,
    user_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<bool, Fallback> {
    if !course_settings.truthy("restrict_quantitative_data") {
        return Ok(false);
    }
    if !flag_on(fenv, ContextRef::Account(root_account_id), "restrict_quantitative_data").await? {
        return Ok(false);
    }
    use canvas_policy::Policy;
    use canvas_policy::ids::{AccountId, UserId};
    use canvas_policy::load::{Scope, load};
    let facts = load(
        pool,
        &Scope {
            users: vec![UserId(user_id)],
            accounts: vec![AccountId(account_id)],
            courses: vec![],
        },
    )
    .await?;
    let mut pf = crate::policy_flags::PolicyFlags::new(registry);
    let is_account_admin = if let Some(acc) = facts.accounts.get(&AccountId(account_id)) {
        pf.settle(fenv, |f| {
            Policy::new(&facts, f, now).grants(acc, Some(UserId(user_id)), "manage")
        })
        .await
        .map_err(crate::api::raised::db_err)?
    } else {
        false
    };
    Ok(!is_account_admin)
}

async fn handle_gradebook_show(
    mut req: Req,
    raw_course_id: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let course_id = match crate::routes::courses::page_course_id(&req, &raw_course_id, &headers, None).await? {
        Ok(id) => id,
        Err(not_found) => return Ok(not_found),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, SHOW_RIGHTS).await?;
    if !(ctx.can("manage_grades") || ctx.can("view_all_grades")) {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts { active_tab: Some("grades"), js_env_from_view: true, ..Default::default() },
        )
        .await;
    }

    let pool = req.ctx.app.db.default_pool();
    let course = db::find_course_by_id(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let now = req.ctx.clock.now_naive();
    let shard = canvas_db::default_shard_id(pool).await?;
    let course_gid = global_id(shard, course.id);
    let me = shell.user.id;
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let course_ref = ContextRef::Course(course.id);
    let acct_ref = ContextRef::Account(course.account_id);
    let root_ref = ContextRef::Account(course.root_account_id);
    let sa_ref = ContextRef::Account(shell.site_admin);

    // Handle `?view=` query param (`requested_gradebook_view`)
    let outcome_gradebook_enabled = flag_on(&fenv, course_ref, "outcome_gradebook").await?;
    if let Some(raw_view) = req.params.get("view").filter(|s| !s.is_empty()) {
        let req_view = if raw_view == "learning_mastery" {
            "learning_mastery"
        } else {
            "gradebook"
        };
        let course_sub = PrefSubKey::Int(course_gid);
        let mut cur = get_gradebook_settings_map(pool, me, &course_sub).await?;
        let pref_view = cur
            .get("gradebook_view")
            .and_then(Value::as_str)
            .unwrap_or("");
        if pref_view != req_view {
            if req_view == "learning_mastery" {
                // write-safety: the same preference; Rails' rerun writes the same
                set_user_preference(
                    pool,
                    me,
                    "gradebook_version",
                    &PrefSubKey::None,
                    Some(&Yaml::Str("gradebook".into())),
                    now,
                )
                .await?;
            }
            cur.insert("gradebook_view".into(), Value::String(req_view.into()));
            let y = json_to_yaml(&Value::Object(cur));
            // write-safety: the requested view; Rails' rerun writes the same
            set_user_preference(pool, me, "gradebook_settings", &course_sub, Some(&y), now).await?;
        }
        if req_view == "learning_mastery" && outcome_gradebook_enabled {
            return render_learning_mastery(
                &req,
                &shell,
                ctx,
                &course,
                &fenv,
                now,
                course_gid,
            )
            .await;
        }
        return Ok(found(&format!("{}/courses/{}/gradebook", shell.base_url, course.id)));
    }

    // Check `gradebook_version` & `preferred_gradebook_view`
    let gb_version = match get_user_preference(pool, me, "gradebook_version", &PrefSubKey::None).await?
    {
        Some(Yaml::Str(s)) => s,
        _ => "default".to_string(),
    };
    if matches!(
        gb_version.as_str(),
        "srgb" | "individual" | "individual_enhanced"
    ) {
        return render_enhanced_individual_gradebook(
            &req,
            &shell,
            ctx,
            &course,
            &fenv,
            now,
            course_gid,
            outcome_gradebook_enabled,
        )
        .await;
    }

    let course_settings_pref =
        get_gradebook_settings_map(pool, me, &PrefSubKey::Int(course_gid)).await?;
    if course_settings_pref
        .get("gradebook_view")
        .and_then(Value::as_str)
        == Some("learning_mastery")
        && outcome_gradebook_enabled
    {
        return render_learning_mastery(
            &req,
            &shell,
            ctx,
            &course,
            &fenv,
            now,
            course_gid,
        )
        .await;
    }

    // Check fallbacks for rare features on default gradebook
    let last_csv = db::last_gradebook_csv(pool, course.id, me).await?;
    let (csv_attachment, csv_attachment_url) = csv_attachment_env(pool, &shell, &last_csv, now).await?;
    let account_chain = db::account_chain_settings(pool, course.account_id).await?;
    let account_chain_ids: Vec<i64> = account_chain.iter().map(|(id, _)| *id).collect();
    let post_grades_ltis = load_post_grades_ltis(
        pool,
        &fenv,
        course.id,
        course.root_account_id,
        &account_chain_ids,
        &shell.base_url,
    )
    .await?;
    // Note: `performance_improvements_for_gradebook` flag is on by default in Canvas,
    // while `Services::PlatformServiceGradebook.use_graphql?` is false unless configured
    // via private DynamicSettings (`platform_service_gradebook.yml`, default `{}`).
    let allows_grade_publishing = course_allows_grade_publishing(pool).await?;

    // Grading periods
    let (gp_group, gp_rows) =
        db::course_grading_periods(pool, course.id, course.enrollment_term_id).await?;
    let has_gp = !gp_rows.is_empty();
    let current_gp_id: Option<i64> = if has_gp {
        if let Some(raw_gpid) = req.params.get("grading_period_id").filter(|s| !s.is_empty()) {
            Some(crate::api::paginate::ruby_to_i(raw_gpid))
        } else {
            let cur = gp_rows
                .iter()
                .find(|p| p.start_date <= now && now <= p.end_date)
                .map(|p| p.id)
                .unwrap_or(0);
            Some(cur)
        }
    } else {
        None
    };

    let (active_gps_json, gp_set_json) =
        build_grading_periods_json(pool, &fenv, &shell, &ctx, gp_group.as_ref(), &gp_rows, now)
            .await?;

    // Grading standards
    let mut codes = vec![format!("course_{}", course.id)];
    for &aid in &account_chain_ids {
        codes.push(format!("account_{aid}"));
    }
    let archived_flag = flag_on(&fenv, sa_ref, "archived_grading_schemes").await?;
    let std_rows = db::grading_standards_for_codes(pool, &codes, archived_flag).await?;
    let mut grading_schemes_json = Vec::with_capacity(std_rows.len());
    for s in &std_rows {
        grading_schemes_json.push(grading_standard_as_json(s)?);
    }
    let (grading_standard_enabled, default_std_data, default_std_points, default_std_scale) =
        resolve_course_grading_standard(pool, &course, &account_chain_ids, now).await?;

    // Colors & custom grade statuses
    let custom_statuses_enabled = flag_on(&fenv, sa_ref, "custom_gradebook_statuses").await?;
    let mut colors_map = Map::new();
    if custom_statuses_enabled {
        for (status_name, color) in db::standard_grade_statuses(pool, course.root_account_id).await? {
            colors_map.insert(status_name, Value::String(color));
        }
    }
    let user_colors =
        get_gradebook_settings_map(pool, me, &PrefSubKey::Str("colors".into())).await?;
    for (k, v) in user_colors {
        colors_map.insert(k, v);
    }
    let custom_statuses_json: Vec<Value> = if custom_statuses_enabled {
        db::custom_grade_statuses(pool, course.root_account_id)
            .await?
            .iter()
            .map(custom_grade_status_as_json)
            .collect()
    } else {
        vec![]
    };

    // Column order & column size preferences
    let col_order_pref =
        get_user_preference(pool, me, "gradebook_column_order", &PrefSubKey::Int(course_gid))
            .await?
            .and_then(|y| yaml_to_json(&y))
            .unwrap_or(Value::Null);
    let mut col_size_map = Map::new();
    if let Some(Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) =
        get_user_preference(pool, me, "gradebook_column_size", &PrefSubKey::Str("shared".into())).await?
    {
        if let Some(Value::Object(m)) = yaml_to_json(&Yaml::Hash(entries)) {
            for (k, v) in m {
                col_size_map.insert(k, v);
            }
        }
    }
    if let Some(Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) =
        get_user_preference(pool, me, "gradebook_column_size", &PrefSubKey::Int(course_gid)).await?
    {
        if let Some(Value::Object(m)) = yaml_to_json(&Yaml::Hash(entries)) {
            for (k, v) in m {
                col_size_map.insert(k, v);
            }
        }
    }

    // Sections visible to user
    let user_vis = db::user_course_visibilities(pool, course.id, me).await?;
    let active_vis: Vec<_> = user_vis
        .iter()
        .filter(|v| {
            v.temporary_enrollment_pairing_id.is_none() || v.es_state.as_deref() == Some("active")
        })
        .collect();
    let limited_to_sec =
        !active_vis.is_empty() && active_vis.iter().all(|v| v.limit_privileges_to_course_section);
    let vis_sec_ids: Option<Vec<i64>> = if limited_to_sec {
        Some(active_vis.iter().map(|v| v.course_section_id).collect())
    } else {
        None
    };
    let visible_sections =
        db::course_visible_sections(pool, course.id, vis_sec_ids.as_deref()).await?;
    let manage_sis = ctx.can("manage_sis");
    let sections_val: Vec<Value> = visible_sections
        .iter()
        .map(|s| section_json(s, course.sis_source_id.as_deref(), manage_sis))
        .collect();

    // Student groups (`gradebook_group_categories_json`)
    let can_view_tags =
        ctx.can("manage_tags_add") || ctx.can("manage_tags_edit") || ctx.can("manage_tags_delete");
    let group_cats =
        db::course_group_categories_with_groups(pool, course.id, can_view_tags).await?;
    let mut student_groups_val = Vec::with_capacity(group_cats.len());
    for gc in group_cats {
        let raw_groups: Value =
            serde_json::from_str(&gc.groups_json).unwrap_or(Value::Array(vec![]));
        let filtered_groups: Vec<Value> = raw_groups
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|g| g.get("id").is_some_and(|v| !v.is_null()))
            .collect();
        student_groups_val.push(json!({
            "id": gc.id,
            "name": gc.name,
            "non_collaborative": gc.non_collaborative,
            "groups": filtered_groups,
        }));
    }

    // Teacher notes custom column
    let teacher_notes_val = db::find_teacher_notes_column(pool, course.id)
        .await?
        .map(|c| custom_column_json(&c));

    // Late policy, modules, post_manually, graded_late_submissions_exist, folder
    let late_policy_val = db::find_late_policy(pool, course.id)
        .await?
        .map(|lp| late_policy_as_json(&lp));
    let has_modules = db::course_has_modules(pool, course.id).await?;
    let post_manually = db::course_post_manually(pool, course.id).await?;
    let graded_late_exists = db::course_has_graded_late_submissions(pool, course.id).await?;
    let roster_count = db::course_large_roster_count(pool, course.id).await?;
    let large_roster_limit: i64 = canvas_db::settings::get(pool, "large_roster_size")
        .await?
        .and_then(|s| s.parse().ok())
        .unwrap_or(5000);
    let allows_uploads_and_sg = roster_count < large_roster_limit;
    let conv_folder_id =
        db::find_or_create_conversation_attachments_folder(pool, me, now).await?;

    // Apply score to ungraded progress
    let allow_apply_score = flag_on(&fenv, acct_ref, "apply_score_to_ungraded").await?;
    let last_score_to_ungraded = if allow_apply_score {
        match db::last_progress_by_tag(pool, course.id, "Course", "apply_score_to_ungraded_assignments").await? {
            Some(p) if p.workflow_state != "failed" => Some(progress_json(&p, &shell.base_url)?),
            _ => None,
        }
    } else {
        None
    };
    let gb_csv_progress = match &last_csv {
        Some((_, p)) => Some(progress_ar_json(pool, p).await?),
        None => None,
    };

    // Settings & feature flags
    let course_settings_parsed = Settings::parse(course.settings.as_deref());
    let root_settings_parsed = Settings::parse(course.root_account_settings.as_deref());
    let gradebook_is_editable = ctx.can("manage_grades");
    let final_grade_override_enabled = flag_on(&fenv, course_ref, "final_grades_override").await?;
    let allow_final_grade_override = final_grade_override_enabled
        && course_setting_str(&course_settings_parsed, "allow_final_grade_override") == Some("true");
    let filter_sg_flag = flag_on(&fenv, root_ref, "filter_speed_grader_by_student_group").await?;
    let filter_sg_setting =
        filter_sg_flag && course_setting_bool(&course_settings_parsed, "filter_speed_grader_by_student_group");
    let show_total_as_points = course_setting_bool(&course_settings_parsed, "show_total_grade_as_points")
        && course.group_weighting_scheme.as_deref() != Some("percent")
        && !gp_group.as_ref().is_some_and(|g| g.weighted.unwrap_or(false));

    let chain_settings_rows = canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;
    let allow_first_last = account_inherited_bool(
        &chain_settings_rows,
        "allow_gradebook_show_first_last_names",
        false,
    ) && flag_on(&fenv, sa_ref, "gradebook_show_first_last_names").await?;
    let allow_view_ungraded = flag_on(&fenv, acct_ref, "view_ungraded_as_zero").await?;
    let assign_enhancements = flag_on(&fenv, course_ref, "assignments_2_student").await?;
    let enhanced_filters = flag_on(&fenv, course_ref, "enhanced_gradebook_filters").await?;
    let hide_zero_quizzes = flag_on(&fenv, sa_ref, "hide_zero_point_quizzes_option").await?;
    let ignore_unposted_anon =
        flag_on(&fenv, root_ref, "grade_calc_ignore_unposted_anonymous").await?;
    let multiselect_filters = flag_on(&fenv, sa_ref, "multiselect_gradebook_filters").await?;
    let post_grades_enhanced = flag_on(&fenv, course_ref, "post_grades_enhanced_modal").await?;
    let proxy_uploads = flag_on(&fenv, sa_ref, "proxy_file_uploads").await?
        && ctx.can("proxy_assignment_submission");
    let restrict_quant = restrict_quantitative_data(
        pool,
        &fenv,
        &req.ctx.app.flags,
        &course_settings_parsed,
        course.root_account_id,
        course.account_id,
        shell.user.id,
        now,
    )
    .await?;
    // `Rubric.rubric_assessment_import_export_enabled?`
    let rubric_ie = flag_on(&fenv, sa_ref, "rubric_assessment_imports_exports").await?
        && flag_on(&fenv, course_ref, "enhanced_rubrics").await?;
    let msg_observers = flag_on(&fenv, sa_ref, "message_observers_of_students_who").await?;
    let show_similarity = flag_on(&fenv, root_ref, "new_gradebook_plagiarism_indicator").await?;
    let stickers = flag_on(&fenv, course_ref, "submission_stickers").await?;
    let use_queue_rl =
        flag_on(&fenv, sa_ref, "use_queue_for_rate_limiting_gradebook_requests").await?;
    let missing_shortcut = flag_on(&fenv, sa_ref, "assignment_missing_shortcut").await?;
    let gp_filter_dates = flag_on(&fenv, sa_ref, "grading_periods_filter_dates").await?;
    let emojis_enabled = flag_on(&fenv, course_ref, "submission_comment_emojis").await?;
    let peer_review_enabled =
        flag_on(&fenv, course_ref, "peer_review_allocation_and_grading").await?;

    let sis_app_token = canvas_db::settings::get(pool, "sis_app_token").await?;
    let sis_app_url = canvas_db::settings::get(pool, "sis_app_url").await?;
    let login_handle_name = root_settings_parsed
        .get("login_handle_name")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let sis_name = root_settings_parsed
        .get("sis_name")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let emoji_deny_list = root_settings_parsed
        .get("emoji_deny_list")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    let base = &shell.base_url;
    let cid = course.id;
    let enrollments_url = format!(
        "{base}/api/v1/courses/{cid}/enrollments?include%5B%5D=avatar_url&include%5B%5D=group_ids&per_page=100&state%5B%5D=active&state%5B%5D=invited&type%5B%5D=StudentEnrollment&type%5B%5D=StudentViewEnrollment"
    );
    let enrollments_concluded_url = format!(
        "{base}/api/v1/courses/{cid}/enrollments?include%5B%5D=avatar_url&include%5B%5D=group_ids&per_page=100&state%5B%5D=active&state%5B%5D=invited&state%5B%5D=completed&type%5B%5D=StudentEnrollment&type%5B%5D=StudentViewEnrollment"
    );

    let mut gb_options = Map::new();
    gb_options.insert("active_grading_periods".into(), json!(active_gps_json));
    gb_options.insert("allow_separate_first_last_names".into(), json!(allow_first_last));
    gb_options.insert("allow_view_ungraded_as_zero".into(), json!(allow_view_ungraded));
    gb_options.insert("allow_apply_score_to_ungraded".into(), json!(allow_apply_score));
    gb_options.insert("assignment_enhancements_enabled".into(), json!(assign_enhancements));
    gb_options.insert("attachment".into(), csv_attachment);
    gb_options.insert("attachment_url".into(), csv_attachment_url);
    gb_options.insert(
        "change_gradebook_version_url".into(),
        json!(format!("/courses/{cid}/gradebook/change_gradebook_version?version=2")),
    );
    gb_options.insert("colors".into(), Value::Object(colors_map));
    gb_options.insert("context_allows_gradebook_uploads".into(), json!(allows_uploads_and_sg));
    gb_options.insert("context_code".into(), json!(format!("course_{cid}")));
    gb_options.insert("context_id".into(), json!(cid.to_string()));
    gb_options.insert("context_sis_id".into(), json!(course.sis_source_id));
    gb_options.insert("context_url".into(), json!(format!("/courses/{cid}")));
    gb_options.insert("course_is_concluded".into(), json!(course_is_completed(&course, now)));
    gb_options.insert("course_name".into(), json!(course.name));
    gb_options.insert(
        "course_settings".into(),
        json!({
            "allow_final_grade_override": allow_final_grade_override,
            "filter_speed_grader_by_student_group": filter_sg_setting,
        }),
    );
    gb_options.insert("course_url".into(), json!(format!("{base}/api/v1/courses/{cid}")));
    gb_options.insert("current_grading_period_id".into(), json!(current_gp_id));
    gb_options.insert(
        "custom_column_datum_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/custom_gradebook_columns/:id/data/:user_id")),
    );
    gb_options.insert("custom_grade_statuses".into(), json!(custom_statuses_json));
    gb_options.insert("custom_grade_statuses_enabled".into(), json!(custom_statuses_enabled));
    gb_options.insert("default_grading_standard".into(), default_std_data.clone());
    gb_options.insert("default_grading_standard_points_based".into(), json!(default_std_points));
    gb_options.insert("default_grading_standard_scaling_factor".into(), json!(default_std_scale));
    gb_options.insert(
        "download_assignment_submissions_url".into(),
        json!(format!("/courses/{cid}/assignments/%7B%7B%20assignment_id%20%7D%7D/submissions?zip=1")),
    );
    gb_options.insert("enhanced_gradebook_filters".into(), json!(enhanced_filters));
    gb_options.insert("hide_zero_point_quizzes".into(), json!(hide_zero_quizzes));
    gb_options.insert("enrollments_url".into(), json!(enrollments_url));
    gb_options.insert("enrollments_with_concluded_url".into(), json!(enrollments_concluded_url));
    gb_options.insert("export_gradebook_csv_url".into(), json!(format!("{base}/courses/{cid}/gradebook_csv")));
    gb_options.insert("final_grade_override_enabled".into(), json!(final_grade_override_enabled));
    gb_options.insert("gradebook_column_order_settings".into(), col_order_pref);
    gb_options.insert(
        "gradebook_column_order_settings_url".into(),
        json!(format!("{base}/courses/{cid}/gradebook/save_gradebook_column_order")),
    );
    gb_options.insert("gradebook_column_size_settings".into(), Value::Object(col_size_map));
    gb_options.insert(
        "gradebook_column_size_settings_url".into(),
        json!(format!("{base}/courses/{cid}/gradebook/change_gradebook_column_size")),
    );
    gb_options.insert("gradebook_csv_progress".into(), json!(gb_csv_progress));
    gb_options.insert("gradebook_score_to_ungraded_progress".into(), json!(last_score_to_ungraded));
    gb_options.insert("gradebook_import_url".into(), json!(format!("/courses/{cid}/gradebook_uploads")));
    gb_options.insert("gradebook_is_editable".into(), json!(gradebook_is_editable));
    gb_options.insert("grade_calc_ignore_unposted_anonymous_enabled".into(), json!(ignore_unposted_anon));
    gb_options.insert("graded_late_submissions_exist".into(), json!(graded_late_exists));
    gb_options.insert("grading_period_set".into(), json!(gp_set_json));
    gb_options.insert("grading_schemes".into(), json!(grading_schemes_json));
    gb_options.insert(
        "grading_standard".into(),
        if grading_standard_enabled { default_std_data } else { Value::Bool(false) },
    );
    gb_options.insert("grading_standard_points_based".into(), json!(default_std_points));
    gb_options.insert("grading_standard_scaling_factor".into(), json!(default_std_scale));
    gb_options.insert("group_weighting_scheme".into(), json!(course.group_weighting_scheme));
    gb_options.insert("has_modules".into(), json!(has_modules));
    gb_options.insert("late_policy".into(), json!(late_policy_val));
    gb_options.insert("login_handle_name".into(), json!(login_handle_name));
    gb_options.insert("message_attachment_upload_folder_id".into(), json!(conv_folder_id.to_string()));
    gb_options.insert("multiselect_gradebook_filters_enabled".into(), json!(multiselect_filters));
    gb_options.insert("outcome_gradebook_enabled".into(), json!(outcome_gradebook_enabled));
    gb_options.insert(
        "performance_controls".into(),
        json!({
            "active_request_limit": 12,
            "api_max_per_page": 100,
            "assignment_groups_per_page": 100,
            "context_modules_per_page": 100,
            "custom_column_data_per_page": 100,
            "custom_columns_per_page": 100,
            "students_chunk_size": 100,
            "submissions_chunk_size": 10,
            "submissions_per_page": 100,
        }),
    );
    let post_grades_feature = flag_on(&fenv, course_ref, "post_grades").await?
        && allows_grade_publishing
        && gradebook_is_editable;
    let publish_to_sis_enabled = course.sis_source_id.is_some()
        && allows_grade_publishing
        && gradebook_is_editable;
    gb_options.insert("post_grades_feature".into(), json!(post_grades_feature));
    gb_options.insert("post_grades_enhanced_modal".into(), json!(post_grades_enhanced));
    gb_options.insert("post_grades_ltis".into(), Value::Array(post_grades_ltis));
    gb_options.insert("post_manually".into(), json!(post_manually));
    gb_options.insert("proxy_submissions_allowed".into(), json!(proxy_uploads));
    gb_options.insert("publish_to_sis_enabled".into(), json!(publish_to_sis_enabled));
    gb_options.insert(
        "publish_to_sis_url".into(),
        json!(format!("/courses/{cid}/details#tab-grade-publishing")),
    );
    gb_options.insert(
        "re_upload_submissions_url".into(),
        json!(format!("/courses/{cid}/gradebook/submissions_upload/%7B%7B%20assignment_id%20%7D%7D")),
    );
    gb_options.insert("restrict_quantitative_data".into(), json!(restrict_quant));
    gb_options.insert(
        "reorder_custom_columns_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/custom_gradebook_columns/reorder")),
    );
    gb_options.insert("rubric_assessment_imports_exports_enabled".into(), json!(rubric_ie));
    gb_options.insert("sections".into(), json!(sections_val));
    gb_options.insert("setting_update_url".into(), json!(format!("{base}/api/v1/courses/{cid}/settings")));
    gb_options.insert("settings".into(), Value::Object(course_settings_pref));
    gb_options.insert(
        "settings_update_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/gradebook_settings")),
    );
    gb_options.insert("show_message_students_with_observers_dialog".into(), json!(msg_observers));
    gb_options.insert("show_similarity_score".into(), json!(show_similarity));
    gb_options.insert("show_total_grade_as_points".into(), json!(show_total_as_points));
    gb_options.insert("sis_app_token".into(), json!(sis_app_token));
    gb_options.insert("sis_app_url".into(), json!(sis_app_url));
    gb_options.insert("sis_name".into(), json!(sis_name));
    gb_options.insert("speed_grader_enabled".into(), json!(allows_uploads_and_sg));
    gb_options.insert("student_groups".into(), json!(student_groups_val));
    gb_options.insert("stickers_enabled".into(), json!(stickers));
    gb_options.insert("teacher_notes".into(), json!(teacher_notes_val));
    gb_options.insert("user_asset_string".into(), json!(format!("user_{me}")));
    gb_options.insert("performance_improvements_for_gradebook".into(), json!(false));
    gb_options.insert("use_queue_for_rate_limiting_gradebook_requests".into(), json!(use_queue_rl));
    gb_options.insert("version".into(), json!(req.params.get("version")));
    gb_options.insert("assignment_missing_shortcut".into(), json!(missing_shortcut));
    gb_options.insert("grading_periods_filter_dates_enabled".into(), json!(gp_filter_dates));
    let gb_options = Value::Object(gb_options);

    let mut env = Map::new();
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;
    insert_student_context_cards_js_env(
        &mut env,
        pool,
        &shell.base_url,
        ToolContext::Course(cid),
        &account_chain_ids,
        |r| ctx.try_can(r),
        ctx.analytics_2,
    )
    .await?;
    env.insert("EMOJIS_ENABLED".into(), json!(emojis_enabled));
    env.insert("EMOJI_DENY_LIST".into(), json!(emoji_deny_list));
    env.insert("GRADEBOOK_OPTIONS".into(), gb_options);
    env.insert(
        "PEER_REVIEW_ALLOCATION_AND_GRADING_ENABLED".into(),
        json!(peer_review_enabled),
    );

    let mut prefetches = prefetch_xhr_tag(&format!("{base}/courses/{cid}/gradebook/user_ids"), "user_ids");
    if has_gp {
        prefetches.push('\n');
        prefetches.push_str(&prefetch_xhr_tag(
            &format!("{base}/courses/{cid}/gradebook/grading_period_assignments"),
            "grading_period_assignments",
        ));
    }

    let l = shell.locale.as_str();
    let instui_nav = shell.flag(Owner::Root, "instui_nav");
    let no_kb = shell.flag(Owner::User, "disable_keyboard_shortcuts");
    let csrf = if req.ctx.csrf.protect {
        masked_csrf(&req.ctx.csrf.token)
    } else {
        String::new()
    };
    let content = render_gradebook_body(l, base, cid, instui_nav, no_kb, msg_observers, &csrf)?;

    let course_name = course.name.as_deref().unwrap_or("");
    let title = crate::i18n::t_inferred(l, "Gradebook - %{context_name}", &[("context_name", course_name)]);
    let mut page = Page {
        title: Some(title),
        js_bundles: vec!["gradebook", "submission_download"],
        css_bundles: vec!["slickgrid", "gradebook"],
        env,
        body_classes: vec!["gradebook", "full-width"],
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.grades", "Grades", &[]),
            format!("/courses/{cid}/grades"),
        )],
        active_tab: Some("grades".into()),
        context_in_env: true,
        content,
        prefetches,
        collapse_course_menu: true,
        raw_env_keys: vec!["GRADEBOOK_OPTIONS.attachment", "GRADEBOOK_OPTIONS.gradebook_csv_progress"],
        ..Default::default()
    };
    page = ctx.page(page);
    let res = page::render(&req, &shell, page).await?;
    // `gradebook_column_size_preferences`: `@current_user.save if
    // @current_user.changed?` (a nil `preferences` loads as {})
    db::save_unset_user_preferences(pool, me, now).await.map_err(Fallback::after_write)?;
    log_grades_access(&req, &shell, &course).await?;
    Ok(res)
}

/// `log_asset_access(["grades", @context], "grades")` in `gradebooks#show`,
/// once the page rendered.
async fn log_grades_access(req: &Req, shell: &Shell, course: &db::CourseRow) -> Result<(), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    canvas_db::courses_rows::log_course_context_access(
        pool,
        shell.user.id,
        course.id,
        course.root_account_id,
        "grades",
        "unknown",
        req.ctx.clock.now_naive(),
    )
    .await
    .map_err(Fallback::after_write)?;
    Ok(())
}

pub(crate) async fn build_grading_periods_json(
    pool: &canvas_db::PgPool,
    fenv: &FlagEnv<'_>,
    shell: &Shell,
    ctx: &CourseShell,
    gp_group: Option<&GradingPeriodGroupRow>,
    gp_rows: &[GradingPeriodRow],
    now: chrono::NaiveDateTime,
) -> Result<(Vec<Value>, Option<Value>), Fallback> {
    let (can_read, can_manage, can_create) = match gp_group.and_then(|g| g.account_id) {
        Some(acct_id) => {
            use canvas_policy::Policy;
            use canvas_policy::ids::{AccountId, UserId};
            use canvas_policy::load::{Scope, load};
            let facts = load(
                pool,
                &Scope {
                    users: vec![UserId(shell.user.id)],
                    accounts: vec![AccountId(acct_id), AccountId(shell.site_admin)],
                    courses: vec![],
                },
            )
            .await?;
            let Some(acct) = facts.accounts.get(&AccountId(acct_id)) else {
                return Ok((vec![], None));
            };
            let mut pf = crate::policy_flags::PolicyFlags::new(fenv.registry);
            let me = Some(UserId(shell.user.id));
            let acct_read = pf
                .settle(fenv, |f| Policy::new(&facts, f, now).grants(acct, me, "read"))
                .await
                .map_err(crate::api::raised::db_err)?;
            let associated = facts
                .user_accounts
                .iter()
                .any(|(u, a, _)| *u == UserId(shell.user.id) && *a == AccountId(acct_id));
            let acct_manage = pf
                .settle(fenv, |f| Policy::new(&facts, f, now).grants(acct, me, "manage"))
                .await
                .map_err(crate::api::raised::db_err)?;
            (acct_read || associated, acct_manage, acct_manage)
        }
        None => (ctx.can("read"), ctx.can("manage"), false),
    };
    let mut active_gps_json = Vec::with_capacity(gp_rows.len());
    let last_idx = gp_rows.len().saturating_sub(1);
    for (idx, p) in gp_rows.iter().enumerate() {
        active_gps_json.push(period_json(
            p,
            can_read,
            can_manage,
            can_create,
            idx == last_idx,
            now,
        )?);
    }
    let gp_set_json = gp_group.map(|g| grading_period_group_json(g, active_gps_json.clone()));
    Ok((active_gps_json, gp_set_json))
}

pub(crate) async fn resolve_course_grading_standard_row(
    pool: &canvas_db::PgPool,
    course: &db::CourseRow,
    account_chain_ids: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<(bool, Option<GradingStandardRow>), Fallback> {
    let mut acct_std: Option<GradingStandardRow> = None;
    for &aid in account_chain_ids {
        if let Some(a) = canvas_db::grading_config_rows::account(pool, aid).await? {
            if let Some(sid) = a.grading_standard_id {
                if sid > 0 {
                    acct_std = db::find_grading_standard(pool, sid).await?;
                }
                break;
            }
        }
    }
    let enabled = course.grading_standard_id.is_some() || acct_std.is_some();
    let effective = match course.grading_standard_id {
        Some(sid) if sid > 0 => db::find_grading_standard(pool, sid).await?,
        Some(_) => None,
        None => {
            if course_is_completed(course, now) {
                None
            } else {
                acct_std
            }
        }
    };
    Ok((enabled, effective))
}

/// `Progress#as_json`, as `gradebook_csv_progress` renders it.
async fn progress_ar_json(pool: &canvas_db::PgPool, p: &db::ProgressRow) -> Result<Value, Fallback> {
    let results = match p.results.as_deref().filter(|s| !s.trim().is_empty()) {
        None => Value::Null,
        Some(raw) => {
            let y = crate::api::raised::yaml(raw)?;
            super::yaml_to_json_lossy(&y)
        }
    };
    let (job, cache_key) = db::progress_job_and_cache_key(pool, p.id).await?;
    let t = |d: chrono::NaiveDateTime| crate::api::json::time(d.and_utc());
    Ok(json!({ "progress": {
        "id": p.id,
        "context_id": p.context_id,
        "context_type": p.context_type,
        "user_id": p.user_id,
        "tag": p.tag,
        "completion": p.completion,
        "delayed_job_id": job,
        "workflow_state": p.workflow_state,
        "created_at": t(p.created_at),
        "updated_at": t(p.updated_at),
        "message": p.message,
        "cache_key_context": cache_key,
        "results": results,
    }}))
}

/// `attachment` and `attachment_url` for the last exported CSV
/// (`GradebookCSV.last_successful_export`).
async fn csv_attachment_env(
    pool: &canvas_db::PgPool,
    shell: &Shell,
    last_csv: &Option<(db::GradebookCsvRow, db::ProgressRow)>,
    now: chrono::NaiveDateTime,
) -> Result<(Value, Value), Fallback> {
    let Some(id) = last_csv.as_ref().and_then(|(c, _)| c.attachment_id) else {
        return Ok((Value::Null, Value::Null));
    };
    let Some(att) = db::gradebook_csv_attachment(pool, id).await? else {
        return Ok((Value::Null, Value::Null));
    };
    let mut json = crate::routes::submissions::zip_attachment_json(&att, now);
    // `Attachment#currently_locked` also counts a hidden file
    if att.file_state.as_deref() == Some("hidden") {
        json["attachment"]["currently_locked"] = json!(true);
    }
    let url = format!(
        "http://{}/{}s/{}/files/{}/download?verifier={}",
        shell.default_host,
        att.context_type.as_deref().unwrap_or("").to_ascii_lowercase(),
        att.context_id.unwrap_or_default(),
        att.id,
        att.uuid.as_deref().unwrap_or(""),
    );
    Ok((json, json!(url)))
}

async fn resolve_course_grading_standard(
    pool: &canvas_db::PgPool,
    course: &db::CourseRow,
    account_chain_ids: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<(bool, Value, bool, f64), Fallback> {
    let (enabled, effective) =
        resolve_course_grading_standard_row(pool, course, account_chain_ids, now).await?;
    let (data, points, scale) = match &effective {
        Some(s) => (
            parse_standard_data_json(s.data.as_deref(), s.version)?,
            s.points_based,
            s.scaling_factor,
        ),
        None => (default_standard_data_json(), false, 1.0_f64),
    };
    Ok((enabled, data, points, scale))
}

pub(crate) async fn resolve_outcome_proficiency_json(
    pool: &canvas_db::PgPool,
    fenv: &FlagEnv<'_>,
    course: &db::CourseRow,
    account_chain_ids: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<Value, Fallback> {
    let root_ref = ContextRef::Account(course.root_account_id);
    if !flag_on(fenv, root_ref, "non_scoring_rubrics").await? {
        return Ok(Value::Null);
    }
    let acct_scales = flag_on(fenv, root_ref, "account_level_mastery_scales").await?;
    let mut found_ratings = None;
    if acct_scales {
        if let Some(p) =
            canvas_db::outcomes_rubrics_rows::find_outcome_proficiency(pool, "Course", course.id, true)
                .await?
        {
            found_ratings = Some(canvas_db::outcomes_rubrics_rows::proficiency_ratings(pool, p.id).await?);
        }
    }
    if found_ratings.is_none() {
        for &aid in account_chain_ids {
            if let Some(p) =
                canvas_db::outcomes_rubrics_rows::find_outcome_proficiency(pool, "Account", aid, true)
                    .await?
            {
                found_ratings =
                    Some(canvas_db::outcomes_rubrics_rows::proficiency_ratings(pool, p.id).await?);
                break;
            }
        }
    }
    if found_ratings.is_none() && acct_scales {
        let (_, ratings) =
            canvas_db::outcomes_rubrics_writes::find_or_create_default_outcome_proficiency(
                pool,
                "Account",
                course.root_account_id,
                course.root_account_id,
                now,
            )
            .await?;
        found_ratings = Some(ratings);
    }
    let Some(ratings) = found_ratings else {
        return Ok(Value::Null);
    };
    let arr: Vec<Value> = ratings
        .iter()
        .map(|r| {
            json!({
                "description": r.description,
                "points": r.points,
                "mastery": r.mastery,
                "color": r.color,
            })
        })
        .collect();
    Ok(json!({ "ratings": arr }))
}

async fn render_learning_mastery(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    course: &db::CourseRow,
    fenv: &FlagEnv<'_>,
    now: chrono::NaiveDateTime,
    course_gid: i64,
) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let cid = course.id;
    let base = &shell.base_url;
    let course_ref = ContextRef::Course(cid);
    let root_ref = ContextRef::Account(course.root_account_id);
    let sa_ref = ContextRef::Account(shell.site_admin);

    let account_chain = db::account_chain_settings(pool, course.account_id).await?;
    let account_chain_ids: Vec<i64> = account_chain.iter().map(|(id, _)| *id).collect();
    let chain_settings_rows =
        canvas_db::page_env_store::account_chain_settings(pool, course.account_id).await?;

    let limit_vis = flag_on(fenv, root_ref, "limit_section_visibility_in_lmgb").await?;
    let vis_sec_ids: Option<Vec<i64>> = if limit_vis {
        let user_vis = db::user_course_visibilities(pool, cid, me).await?;
        let active_vis: Vec<_> = user_vis
            .iter()
            .filter(|v| {
                v.temporary_enrollment_pairing_id.is_none()
                    || v.es_state.as_deref() == Some("active")
            })
            .collect();
        let limited =
            !active_vis.is_empty() && active_vis.iter().all(|v| v.limit_privileges_to_course_section);
        if limited {
            Some(active_vis.iter().map(|v| v.course_section_id).collect())
        } else {
            None
        }
    } else {
        None
    };
    let visible_sections = db::course_visible_sections(pool, cid, vis_sec_ids.as_deref()).await?;
    let manage_sis = ctx.can("manage_sis");
    let sections_val: Vec<Value> = visible_sections
        .iter()
        .map(|s| section_json(s, course.sis_source_id.as_deref(), manage_sis))
        .collect();

    let conv_folder_id = db::find_or_create_conversation_attachments_folder(pool, me, now).await?;
    let course_settings_pref =
        get_gradebook_settings_map(pool, me, &PrefSubKey::Int(course_gid)).await?;

    let acct_mastery_scales = flag_on(fenv, root_ref, "account_level_mastery_scales").await?;
    let friendly_desc = flag_on(fenv, sa_ref, "outcomes_friendly_description").await?;
    let student_reporting = flag_on(fenv, course_ref, "lmgb_student_reporting").await?;
    let improved_lmgb = flag_on(fenv, course_ref, "improved_lmgb").await?;
    let outcome_avg = flag_on(fenv, root_ref, "outcome_average_calculation").await?;
    let os_results = flag_on(fenv, course_ref, "outcome_service_results_to_canvas").await?;
    let new_decay = flag_on(fenv, root_ref, "outcomes_new_decaying_average_calculation").await?;
    let allow_diff_tags = account_inherited_bool(
        &chain_settings_rows,
        "allow_assign_to_differentiation_tags",
        false,
    ) && ctx.can("manage_tags_add");
    let outcome_prof =
        resolve_outcome_proficiency_json(pool, fenv, course, &account_chain_ids, now).await?;

    let mut gb_options = Map::new();
    gb_options.insert("context_id".into(), json!(cid.to_string()));
    gb_options.insert("context_url".into(), json!(format!("/courses/{cid}")));
    gb_options.insert("ACCOUNT_LEVEL_MASTERY_SCALES".into(), json!(acct_mastery_scales));
    gb_options.insert("OUTCOMES_FRIENDLY_DESCRIPTION".into(), json!(friendly_desc));
    gb_options.insert("LMGB_STUDENT_REPORTING".into(), json!(student_reporting));
    gb_options.insert("outcome_proficiency".into(), outcome_prof);
    gb_options.insert(
        "message_attachment_upload_folder_id".into(),
        json!(conv_folder_id.to_string()),
    );
    gb_options.insert(
        "permissions".into(),
        json!({ "allow_assign_to_differentiation_tags": allow_diff_tags }),
    );
    gb_options.insert("sections".into(), json!(sections_val));
    gb_options.insert("settings".into(), Value::Object(course_settings_pref));
    gb_options.insert(
        "settings_update_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/gradebook_settings")),
    );
    gb_options.insert("IMPROVED_LMGB".into(), json!(improved_lmgb));

    let mut env = Map::new();
    insert_tutorial_js_env(&mut env, pool, fenv, shell, true, ctx.can("manage")).await?;
    insert_student_context_cards_js_env(
        &mut env,
        pool,
        &shell.base_url,
        ToolContext::Course(cid),
        &account_chain_ids,
        |r| ctx.try_can(r),
        ctx.analytics_2,
    )
    .await?;
    env.insert("GRADEBOOK_OPTIONS".into(), Value::Object(gb_options));
    env.insert("OUTCOME_AVERAGE_CALCULATION".into(), json!(outcome_avg));
    env.insert("outcome_service_results_to_canvas".into(), json!(os_results));
    env.insert(
        "OUTCOMES_NEW_DECAYING_AVERAGE_CALCULATION".into(),
        json!(new_decay),
    );

    let l = shell.locale.as_str();
    let instui_nav = shell.flag(Owner::Root, "instui_nav");
    let h1 = html_escape(&crate::i18n::t_inferred(l, "Learning Mastery", &[]));
    let (js_bundles, content) = if improved_lmgb {
        (
            vec!["learning_mastery_v2"],
            "<div id=\"gradebook_wrapper\">\n    <div id=\"learning_mastery_gradebook\"></div>\n</div>".to_string(),
        )
    } else {
        let pad = if instui_nav { "2.25em 0" } else { "0.4em 0" };
        (
            vec!["learning_mastery"],
            format!(
                r#"<div id="gradebook_wrapper">
    <h1 class="screenreader-only">{h1}</h1>
    <div class="outcome-gradebook-container">
      <nav style="display: flex; justify-content: space-between; padding: {pad};">
        <span
          style="display: flex; flex-direction: column; justify-content: center;"
          data-component="GradebookMenu"></span>
        <div class="outcome-menus">
          <span data-component="SectionFilter" data-variant="DefaultGradebookLearningMastery"></span>
        </div>
      </nav>

      <div class="outcome-gradebook"></div>
      <div id="outcome-gradebook-paginator" style="height: 2.375em"></div>
    </div>
</div>"#
            ),
        )
    };

    let course_name = course.name.as_deref().unwrap_or("");
    let title = crate::i18n::t_inferred(l, "Learning Mastery - %{context_name}", &[("context_name", course_name)]);
    let page = ctx.page(Page {
        title: Some(title),
        js_bundles,
        css_bundles: vec!["slickgrid", "learning_mastery"],
        env,
        body_classes: vec!["gradebook", "full-width"],
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.grades", "Grades", &[]),
            format!("/courses/{cid}/grades"),
        )],
        active_tab: Some("grades".into()),
        context_in_env: true,
        content,
        collapse_course_menu: true,
        ..Default::default()
    });
    let res = page::render(req, shell, page).await?;
    log_grades_access(req, shell, course).await?;
    Ok(res)
}

#[allow(clippy::too_many_arguments)]
async fn render_enhanced_individual_gradebook(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    course: &db::CourseRow,
    fenv: &FlagEnv<'_>,
    now: chrono::NaiveDateTime,
    course_gid: i64,
    outcome_gradebook_enabled: bool,
) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let cid = course.id;
    let base = &shell.base_url;
    let course_ref = ContextRef::Course(cid);
    let acct_ref = ContextRef::Account(course.account_id);
    let root_ref = ContextRef::Account(course.root_account_id);
    let sa_ref = ContextRef::Account(shell.site_admin);

    let last_csv = db::last_gradebook_csv(pool, cid, me).await?;
    let (_, csv_attachment_url) = csv_attachment_env(pool, shell, &last_csv, now).await?;
    let allows_grade_publishing = course_allows_grade_publishing(pool).await?;

    let (gp_group, gp_rows) =
        db::course_grading_periods(pool, cid, course.enrollment_term_id).await?;
    let (active_gps_json, gp_set_json) =
        build_grading_periods_json(pool, fenv, shell, &ctx, gp_group.as_ref(), &gp_rows, now)
            .await?;

    let account_chain = db::account_chain_settings(pool, course.account_id).await?;
    let account_chain_ids: Vec<i64> = account_chain.iter().map(|(id, _)| *id).collect();
    let mut codes = vec![format!("course_{cid}")];
    for &aid in &account_chain_ids {
        codes.push(format!("account_{aid}"));
    }
    // `GradingStandard.for(@context)` with default `include_archived: false`
    let std_rows = db::grading_standards_for_codes(pool, &codes, false).await?;
    let mut grading_schemes_json = Vec::with_capacity(std_rows.len());
    for s in &std_rows {
        grading_schemes_json.push(grading_standard_as_json(s)?);
    }
    let (grading_standard_enabled, default_std_data, default_std_points, default_std_scale) =
        resolve_course_grading_standard(pool, course, &account_chain_ids, now).await?;

    let teacher_notes_val = db::find_teacher_notes_column(pool, cid)
        .await?
        .map(|c| custom_column_json(&c));
    let conv_folder_id = db::find_or_create_conversation_attachments_folder(pool, me, now).await?;
    let gb_csv_progress = match &last_csv {
        Some((_, p)) => Some(progress_ar_json(pool, p).await?),
        None => None,
    };
    let course_settings_pref =
        get_gradebook_settings_map(pool, me, &PrefSubKey::Int(course_gid)).await?;

    let course_settings_parsed = Settings::parse(course.settings.as_deref());
    let gradebook_is_editable = ctx.can("manage_grades");
    let final_grade_override_enabled = flag_on(fenv, course_ref, "final_grades_override").await?;
    let allow_final_grade_override = final_grade_override_enabled
        && course_setting_str(&course_settings_parsed, "allow_final_grade_override") == Some("true");
    let filter_sg_flag = flag_on(fenv, root_ref, "filter_speed_grader_by_student_group").await?;
    let filter_sg_setting = filter_sg_flag
        && course_setting_bool(&course_settings_parsed, "filter_speed_grader_by_student_group");
    let show_total_as_points =
        course_setting_bool(&course_settings_parsed, "show_total_grade_as_points")
            && course.group_weighting_scheme.as_deref() != Some("percent")
            && !gp_group.as_ref().is_some_and(|g| g.weighted.unwrap_or(false));
    let grades_are_weighted = gp_group.as_ref().is_some_and(|g| g.weighted.unwrap_or(false))
        || course.group_weighting_scheme.as_deref() == Some("percent");

    let assign_enhancements = flag_on(fenv, course_ref, "assignments_2_student").await?;
    let ignore_unposted_anon =
        flag_on(fenv, root_ref, "grade_calc_ignore_unposted_anonymous").await?;
    let proxy_uploads = flag_on(fenv, sa_ref, "proxy_file_uploads").await?
        && ctx.can("proxy_assignment_submission");
    let allow_view_ungraded = flag_on(fenv, acct_ref, "view_ungraded_as_zero").await?;
    let stickers = flag_on(fenv, course_ref, "submission_stickers").await?;

    let mut gb_options = Map::new();
    gb_options.insert("active_grading_periods".into(), json!(active_gps_json));
    gb_options.insert("assignment_enhancements_enabled".into(), json!(assign_enhancements));
    gb_options.insert("attachment_url".into(), csv_attachment_url);
    gb_options.insert(
        "change_grade_url".into(),
        json!(format!(
            "{base}/api/v1/courses/{cid}/assignments/:assignment/submissions/:submission?include%5B%5D=visibility&include%5B%5D=sub_assignment_submissions"
        )),
    );
    gb_options.insert(
        "course_settings".into(),
        json!({
            "allow_final_grade_override": allow_final_grade_override,
            "filter_speed_grader_by_student_group": filter_sg_setting,
        }),
    );
    gb_options.insert("context_id".into(), json!(cid.to_string()));
    gb_options.insert("context_url".into(), json!(format!("/courses/{cid}")));
    gb_options.insert(
        "custom_column_data_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/custom_gradebook_columns/:id/data?per_page=100")),
    );
    gb_options.insert(
        "custom_column_datum_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/custom_gradebook_columns/:id/data/:user_id")),
    );
    gb_options.insert(
        "custom_column_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/custom_gradebook_columns/:id")),
    );
    gb_options.insert(
        "custom_columns_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/custom_gradebook_columns")),
    );
    gb_options.insert(
        "export_gradebook_csv_url".into(),
        json!(format!("{base}/courses/{cid}/gradebook_csv")),
    );
    gb_options.insert("final_grade_override_enabled".into(), json!(final_grade_override_enabled));
    gb_options.insert(
        "grade_calc_ignore_unposted_anonymous_enabled".into(),
        json!(ignore_unposted_anon),
    );
    gb_options.insert("gradebook_csv_progress".into(), json!(gb_csv_progress));
    gb_options.insert("gradebook_is_editable".into(), json!(gradebook_is_editable));
    gb_options.insert("grades_are_weighted".into(), json!(grades_are_weighted));
    gb_options.insert("grading_period_set".into(), json!(gp_set_json));
    gb_options.insert("grading_schemes".into(), json!(grading_schemes_json));
    gb_options.insert(
        "grading_standard".into(),
        if grading_standard_enabled { default_std_data } else { Value::Bool(false) },
    );
    gb_options.insert("grading_standard_points_based".into(), json!(default_std_points));
    gb_options.insert("grading_standard_scaling_factor".into(), json!(default_std_scale));
    gb_options.insert("group_weighting_scheme".into(), json!(course.group_weighting_scheme));
    gb_options.insert("outcome_gradebook_enabled".into(), json!(outcome_gradebook_enabled));
    gb_options.insert(
        "outcome_rollups_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/outcome_rollups?per_page=100")),
    );
    gb_options.insert("proxy_submissions_allowed".into(), json!(proxy_uploads));
    let publish_to_sis_enabled = course.sis_source_id.is_some()
        && allows_grade_publishing
        && gradebook_is_editable;
    gb_options.insert("publish_to_sis_enabled".into(), json!(publish_to_sis_enabled));
    gb_options.insert(
        "publish_to_sis_url".into(),
        json!(format!("/courses/{cid}/details#tab-grade-publishing")),
    );
    gb_options.insert(
        "reorder_custom_columns_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/custom_gradebook_columns/reorder")),
    );
    gb_options.insert("save_view_ungraded_as_zero_to_server".into(), json!(allow_view_ungraded));
    gb_options.insert(
        "setting_update_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/settings")),
    );
    gb_options.insert("settings".into(), Value::Object(course_settings_pref));
    gb_options.insert(
        "settings_update_url".into(),
        json!(format!("{base}/api/v1/courses/{cid}/gradebook_settings")),
    );
    gb_options.insert("show_total_grade_as_points".into(), json!(show_total_as_points));
    gb_options.insert("stickers_enabled".into(), json!(stickers));
    gb_options.insert("teacher_notes".into(), json!(teacher_notes_val));
    gb_options.insert(
        "message_attachment_upload_folder_id".into(),
        json!(conv_folder_id.to_string()),
    );
    gb_options.insert(
        "download_assignment_submissions_url".into(),
        json!(format!("/courses/{cid}/assignments/:assignment/submissions?zip=1")),
    );

    let mut env = Map::new();
    env.insert("GRADEBOOK_OPTIONS".into(), Value::Object(gb_options));

    let assets = crate::page::assets::get().map_err(Fallback)?;
    let entries = assets.entries();
    let mut prefetches = String::new();
    for url in assets.scripts_for("enhanced_individual_gradebook") {
        if !entries.contains(&url) {
            prefetches.push_str(&format!(
                "<link rel=\"preload\" href=\"{}\" as=\"script\" type=\"text/javascript\">\n",
                html_escape(&url)
            ));
        }
    }
    prefetches.push_str("<script>\n//<![CDATA[\n(window.deferredBundles || (window.deferredBundles = [])).push('enhanced_individual_gradebook');\n//]]>\n</script>");

    let l = shell.locale.as_str();
    let page = ctx.page(Page {
        title: Some(crate::i18n::t_inferred(l, "Gradebook: Individual View", &[])),
        js_bundles: vec![],
        css_bundles: vec!["enhanced_individual_gradebook"],
        env,
        body_classes: vec![],
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.grades", "Grades", &[]),
            format!("/courses/{cid}/grades"),
        )],
        active_tab: Some("grades".into()),
        context_in_env: true,
        content: String::new(),
        prefetches,
        raw_env_keys: vec!["GRADEBOOK_OPTIONS.gradebook_csv_progress"],
        ..Default::default()
    });
    let res = page::render(req, shell, page).await?;
    log_grades_access(req, shell, course).await?;
    Ok(res)
}

fn render_bold_md(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    let mut bold = false;
    for part in raw.split("**") {
        if bold {
            out.push_str("<strong>");
            out.push_str(&html_escape(part));
            out.push_str("</strong>");
        } else {
            out.push_str(&html_escape(part));
        }
        bold = !bold;
    }
    out
}

fn render_gradebook_body(
    l: &str,
    base: &str,
    cid: i64,
    instui_nav: bool,
    no_keyboard_shortcuts: bool,
    show_msg_observers: bool,
    csrf_token: &str,
) -> Result<String, Fallback> {
    let assets = crate::page::assets::get().map_err(Fallback)?;
    let loader_img = assets
        .url_for("images/ajax-loader-small.gif")
        .unwrap_or_else(|| "/images/ajax-loader-small.gif".to_string());
    let toolbar_id = if instui_nav {
        "gradebook-toolbar"
    } else {
        "gradebook-toolbar-instui-nav"
    };
    let toolbar_class = if instui_nav { "" } else { "toolbar" };
    let kb_div = if no_keyboard_shortcuts {
        ""
    } else {
        "<div id=\"keyboard_navigation\"></div>\n"
    };
    let kb_btn = if !instui_nav && !no_keyboard_shortcuts {
        let kb_txt = html_escape(&crate::i18n::t_inferred(l, "Keyboard Shortcuts", &[]));
        format!(
            "<button id=\"keyboard-shortcuts\" class=\"Button--icon-action Button--active\" type=\"button\" style=\"margin-right: 12px\">\n  <span class=\"screenreader-only\">{kb_txt}</span>\n  <i class=\"icon-keyboard-shortcuts\"></i>\n</button>\n"
        )
    } else {
        String::new()
    };
    let msg_observers_span = if show_msg_observers {
        "\n  <span data-component=\"MessageStudentsWithObserversModal\"></span>"
    } else {
        ""
    };
    let csrf_input = if csrf_token.is_empty() {
        "<input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />".to_string()
    } else {
        format!(
            "<input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />",
            html_escape(csrf_token)
        )
    };
    let h1 = html_escape(&crate::i18n::t_inferred(l, "Gradebook", &[]));
    let a11y_warn = html_escape(&crate::i18n::t_inferred(
        l,
        "Warning: For improved accessibility, please click here to use the Individual View Gradebook.",
        &[],
    ));
    let msg_who = html_escape(&crate::i18n::t_inferred(l, "Message students who...", &[]));
    let for_title = crate::i18n::t_inferred(l, "for %{title}", &[("title", "<span class=\"asset_title\">&nbsp;</span>")]);
    let msg_type = html_escape(&crate::i18n::t_inferred(l, "Message Type", &[]));
    let cutoff_lbl = html_escape(&crate::i18n::t_inferred(l, "cutoff score", &[]));
    let out_of = crate::i18n::t_inferred(
        l,
        "out of %{points_possible}",
        &[("points_possible", "<span class=\"points_possible\">&nbsp;</span>")],
    );
    let subj_lbl = html_escape(&crate::i18n::before_label(
        l,
        &crate::i18n::t(l, "shared.message_students.labels.subject", "Subject", &[]),
    ));
    let body_lbl = html_escape(&crate::i18n::before_label(
        l,
        &crate::i18n::t(l, "shared.message_students.labels.body", "Message", &[]),
    ));
    let cancel_btn = html_escape(&crate::i18n::t_inferred(l, "Cancel", &[]));
    let send_btn = html_escape(&crate::i18n::t_inferred(l, "Send Message", &[]));
    let dl_msg = render_bold_md(&crate::i18n::t(
        l,
        "submissions.submission_download.download_message",
        "**Your student submissions are being gathered** and compressed into a zip file. This may take some time, depending on the size and number of submission files.",
        &[],
    ));
    let loading_alt = html_escape(&crate::i18n::t_inferred(l, "Loading", &[]));
    let gathering = html_escape(&crate::i18n::t_inferred(l, "Gathering Files...", &[]));
    Ok(format!(
        r#"{kb_div}<div id="gradebook_wrapper">
  <h1 class="screenreader-only">{h1}</h1>

  <div class="assignment-gradebook-container">
    <div class="accessibility_warning">
      <a id="accessibility_warning" class="screenreader-only" href="/courses/{cid}/gradebook/change_gradebook_version?version=srgb">{a11y_warn}</a>
    </div>

    <div id="{toolbar_id}" class="{toolbar_class}">
      <div class="gradebook-menus">
        <span data-component="GradebookMenu" data-variant="DefaultGradebook"></span>
        <span data-component="ViewOptionsMenu"></span>
        <span data-component="ActionMenu"></span>
      </div>

      <div class="gradebook-filter-container" id="assignment-group-filter-container"></div>
      <div class="gradebook-filter-container" id="grading-periods-filter-container"></div>
      <div class="gradebook-filter-container" id="modules-filter-container"></div>
      <div class="gradebook-filter-container" id="sections-filter-container"></div>
      <div class="gradebook-filter-container" id="student-group-filter-container"></div>

      <div id="gradebook-actions">
        {kb_btn}<span data-component="EnhancedActionMenu"></span>

        <div class="gradebook_menu" >
          <span id="gradebook-settings-modal-button-container"></span>
          <span data-component="GradebookSettingsModal"></span>
        </div>
      </div>
    </div>
    <div id="gradebook_app"></div>
    <div id="gradebook-grid-wrapper" class="use-css-transitions-for-show-hide" style="display:none;">
      <div id="gradebook_grid"></div>
    </div>
    <div style="display:none;">
      <div id="message_students_dialog" style="display: none;">
  <form id="message_assignment_recipients" action="{base}/conversations" accept-charset="UTF-8" method="post">{csrf_input}
    <input type="hidden" name="recipients" id="recipients" value="" class="recipient_ids" autocomplete="off" />
    <input type="hidden" name="group_conversation" id="group_conversation" value="true" autocomplete="off" />
    <input type="hidden" name="bulk_message" id="bulk_message" value="true" autocomplete="off" />
    <input type="hidden" name="context_code" id="context_code" value="" autocomplete="off" />
    <input type="hidden" name="mode" id="mode" value="async" autocomplete="off" />
    <h2>{msg_who}</h2>
    <div style="margin-bottom: 15px;">
      {for_title}
    </div>
    <div style="margin-bottom: 10px;">
      <select class="message_types" aria-label="{msg_type}">
      </select>
      <span class="cutoff_holder">
        <input type="text" class="cutoff_score" style="width: 3em;" aria-label="{cutoff_lbl}" aria-describedby="out_of" />
        <span class="out_of" id="out_of">
          {out_of}
        </span>
      </span>
    </div>
    <ul class="student_list">
      <li class="student blank" style="display: none;">
        <span class="name">&nbsp;</span>
        <span class="score">&nbsp;</span>
        <button class="remove-button Button Button--icon-action"><i class="icon-x"></i></button>
      </li>
    </ul>
    <div class="clear"></div>
    <table class="formtable" style="width: 100%;">
      <tr>
        <td style="font-weight: bold;" colspan="2">
          <label for="subject">{subj_lbl}</label>
          <input type="text" name="subject" id="subject" value="" style="width: 90%;" />
        </td>
      </tr>
      <tr>
        <td style="font-weight: bold;" colspan="2">
          <label for="body">{body_lbl}</label>
          <textarea name="body" id="body" style="width: 90%; height: 100px;"></textarea>
        </td>
      </tr>
    </table>
    <div class="button-container">
      <button class="Button cancel_button">{cancel_btn}</button>
      <button type="submit" class="Button Button--primary send_button">{send_btn}</button>
    </div>
</form></div>
      <div id="download_submissions_dialog" style="display: none;">
  <i class="icon-download" aria-hidden="true"></i> {dl_msg}
  <div class="progress" style="margin: 10px 5px;">
  </div>
  <div class="status_box" style="text-align: center;">
    <img style="visibility: hidden;" class="status_loader" alt="{loading_alt}" src="{loader_img}" />&nbsp;<span class="status">{gathering}</span>
  </div>
</div>
    </div>
  </div>

  <span data-component="GridColor"></span>
  <span data-component="StatusesModal"></span>
  <span data-component="AnonymousSpeedGraderAlert"></span>
  <span data-component="ApplyScoreToUngradedModal"></span>{msg_observers_span}

  <div id="assignment-posting-policy-tray"></div>
  <div id="hide-assignment-grades-tray"></div>
  <div id="post-assignment-grades-tray"></div>
</div>"#
    ))
}

// ---------------------------------------------------------------------------
// GET /courses/{course_id}/gradebook/history (`gradebooks#history` — 17 reqs)
// ---------------------------------------------------------------------------

pub async fn gradebook_history_page(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    if crate::api::format::segment(&course_id).is_err() {
        return crate::api::format::no_route(&app, req).await;
    }
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| handle_gradebook_history_page(req, course_id, headers))
    .await
}

async fn handle_gradebook_history_page(mut req: Req, raw_course_id: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let course_id = match crate::routes::courses::page_course_id(&req, &raw_course_id, &headers, None).await? {
        Ok(id) => id,
        Err(not_found) => return Ok(not_found),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, &["manage_grades", "view_all_grades"]).await?;
    if !(ctx.can("manage_grades") || ctx.can("view_all_grades")) {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course_id, Some("grades"))));
    }

    let pool = req.ctx.app.db.default_pool();
    let course = db::find_course_by_id(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let now = req.ctx.clock.now_naive();
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let course_ref = ContextRef::Course(course.id);
    let outcome_gb = flag_on(&fenv, course_ref, "outcome_gradebook").await?;
    let fgo_flag = flag_on(&fenv, course_ref, "final_grades_override").await?;
    let cs = Settings::parse(course.settings.as_deref());
    let override_enabled =
        fgo_flag && course_setting_str(&cs, "allow_final_grade_override") == Some("true");

    let mut env = Map::new();
    env.insert("COURSE_URL".into(), json!(format!("/courses/{}", course.id)));
    env.insert("COURSE_IS_CONCLUDED".into(), json!(course_is_completed(&course, now)));
    env.insert("OUTCOME_GRADEBOOK_ENABLED".into(), json!(outcome_gb));
    env.insert("OVERRIDE_GRADES_ENABLED".into(), json!(override_enabled));

    let l = shell.locale.as_str();
    let hist_title = crate::i18n::t_inferred(l, "Gradebook History", &[]);
    let grades_lbl = crate::i18n::t(l, "crumbs.grades", "Grades", &[]);
    // Rails `gradebooks#history` runs `crumbs.delete_if { |c| c[0] == "Grades" }`,
    // which only strips the English crumb and leaves translated Grades crumbs intact.
    let mut crumbs = Vec::new();
    if grades_lbl != "Grades" {
        crumbs.push(Crumb::link(grades_lbl, format!("/courses/{}/grades", course.id)));
    }
    crumbs.push(Crumb::link(
        hist_title.clone(),
        format!("/courses/{}/gradebook/history", course.id),
    ));
    let page = ctx.page(Page {
        title: Some(hist_title),
        js_bundles: vec!["gradebook_history"],
        env,
        body_classes: vec!["full-width", "padless-content"],
        crumbs,
        active_tab: Some("grades".into()),
        context_in_env: true,
        content: String::new(),
        ..Default::default()
    });
    page::render(&req, &shell, page).await
}

// ---------------------------------------------------------------------------
// GET /courses/{course_id}/gradebook_uploads/new & /gradebook_uploads (36 reqs)
// ---------------------------------------------------------------------------

pub async fn gradebook_uploads_new(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    if crate::api::format::segment(&course_id).is_err() {
        return crate::api::format::no_route(&app, req).await;
    }
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| handle_gradebook_uploads_new(req, course_id, headers)).await
}

async fn handle_gradebook_uploads_new(
    mut req: Req,
    raw_course_id: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let course_id = match crate::routes::courses::page_course_id(&req, &raw_course_id, &headers, None).await? {
        Ok(id) => id,
        Err(not_found) => return Ok(not_found),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, &["manage_grades"]).await?;
    if !ctx.can("manage_grades") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None)));
    }

    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    if let Some(prev) = db::find_gradebook_upload(pool, course_id, shell.user.id).await? {
        let stale = (now - prev.created_at).num_minutes() >= 60
            || prev.progress_workflow_state.as_deref() == Some("failed");
        if stale {
            db::delete_gradebook_upload(pool, prev.id).await?;
        } else {
            let mut res = found(&format!(
                "{}/courses/{course_id}/gradebook_upload",
                shell.base_url
            ));
            let h = res.headers_mut();
            h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
            h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
            return Ok(res);
        }
    }

    let l = shell.locale.as_str();
    let course_name = ctx.course.name.as_deref().unwrap_or("");
    let upload_gb = crate::i18n::t_inferred(l, "Upload Gradebook", &[]);
    let title = crate::i18n::join_title(l, &[&upload_gb, course_name]);
    let import_lbl = crate::i18n::t_inferred(l, "Import", &[]);
    let instui_nav = shell.flag(Owner::Root, "instui_nav");
    let crumbs = if instui_nav {
        vec![
            Crumb::link(
                crate::i18n::t_inferred(l, "Grades", &[]),
                format!("/courses/{course_id}/grades"),
            ),
            Crumb::text(import_lbl.clone()),
        ]
    } else {
        vec![]
    };
    let heading = if instui_nav {
        format!(
            "<h1 class=\"ic-Action-header__Heading ic-Action-header-title\">{}</h1>",
            html_escape(&import_lbl)
        )
    } else {
        format!(
            "<h1 class=\"ic-Action-header__Heading\">{}</h1>",
            html_escape(&title)
        )
    };
    let csrf_input = if req.ctx.csrf.protect {
        format!(
            r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#,
            html_escape(&masked_csrf(&req.ctx.csrf.token))
        )
    } else {
        String::new()
    };
    let choose_csv = html_escape(&crate::i18n::t_inferred(l, "Choose a CSV file to upload:", &[]));
    let guide_url = html_escape(instructor_import_grades_url(l));
    let csv_help = html_escape(&crate::i18n::t_inferred(l, "What should the CSV file look like?", &[]));
    let upload_data = html_escape(&crate::i18n::t_inferred(l, "Upload Data", &[]));
    let content = format!(
        r#"<div class="grid-row">
  <div class="col-xs-12 col-md-8">

    <div class="ic-Action-header" style="margin-bottom: 2.25rem">
      <div class="ic-Action-header__Primary">
      {heading}
      </div>
    </div>

    <form class="ic-Form-group" id="new_gradebook_upload" title="{choose_csv}" enctype="multipart/form-data" action="/courses/{course_id}/gradebook_uploads" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{csrf_input}
      <p style="margin-top: 0">
        <a class="icon-question" target="_blank" href="{guide_url}">{csv_help}</a>
      </p>
      <div class="ic-Form-control">
        <label class="ic-Label" for="gradebook_upload_uploaded_data">{choose_csv}</label>
        <input class="ic-Input" type="file" name="gradebook_upload[uploaded_data]" id="gradebook_upload_uploaded_data" />
      </div>

      <div class="ic-Form-actions">
        <input type="submit" name="commit" value="{upload_data}" class="Button Button--primary" data-disable-with="{upload_data}" />
      </div>
</form>  </div>
</div>"#
    );

    let page = ctx.page(Page {
        title: Some(title),
        crumbs,
        context_in_env: true,
        js_env_from_view: true,
        content,
        ..Default::default()
    });
    page::render(&req, &shell, page).await
}

/// Ports `GradebooksController#post_grades_ltis` (`app/controllers/gradebooks_controller.rb:440-488`)
/// via `Lti::AppLaunchCollator.bookmarked_collection(@context, [:post_grades]).paginate(per_page: 11)`.
async fn load_post_grades_ltis(
    pool: &canvas_db::PgPool,
    fenv: &FlagEnv<'_>,
    course_id: i64,
    root_account_id: i64,
    account_chain_ids: &[i64],
    base_url: &str,
) -> Result<Vec<Value>, Fallback> {
    use canvas_db::lti_rows as lti_db;
    use crate::routes::lti::settings as lti_settings;

    const MAX_POST_GRADES_TOOLS_PLUS_ONE: usize = 11;
    let mut all_tools =
        lti_db::list_active_tools_for_contexts(pool, &[course_id], account_chain_ids, &[]).await?;
    if flag_on(fenv, ContextRef::Account(root_account_id), "lti_registrations_next").await?
        && all_tools.iter().any(|t| t.lti_version != "1.1")
    {
        let mut paths = Vec::with_capacity(account_chain_ids.len() + 1);
        let mut cur = String::new();
        for &aid in account_chain_ids.iter().rev() {
            cur.push_str(&format!("a{aid}."));
            paths.push(cur.clone());
        }
        cur.push_str(&format!("c{course_id}."));
        paths.push(cur);
        let allowed_ids: std::collections::HashSet<i64> =
            lti_db::context_control_available_deployment_ids(pool, &paths)
                .await?
                .into_iter()
                .collect();
        all_tools.retain(|t| t.lti_version == "1.1" || allowed_ids.contains(&t.id));
    }
    let tool_ids: Vec<i64> = all_tools.iter().map(|t| t.id).collect();

    let placement_rows = lti_db::placements_for_tools(pool, &tool_ids).await?;
    let mut has_post_grades_ids: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for (tid, p) in placement_rows {
        if p == "post_grades" {
            has_post_grades_ids.insert(tid);
        }
    }

    enum Item {
        Lti1(lti_db::ExternalToolRow),
        Lti2(lti_db::MessageHandlerLaunchRow),
    }
    impl Item {
        fn sort_key(&self) -> (String, i64) {
            match self {
                Item::Lti1(t) => (t.name.to_lowercase(), t.id),
                Item::Lti2(m) => (m.resource_name.to_lowercase(), m.id),
            }
        }
    }

    let mut items: Vec<Item> = all_tools
        .into_iter()
        .filter(|t| has_post_grades_ids.contains(&t.id))
        .map(Item::Lti1)
        .collect();

    let proxies =
        lti_db::find_proxies_for_context(pool, "Course", course_id, account_chain_ids, true).await?;
    if !proxies.is_empty() {
        let proxy_ids: Vec<i64> = proxies.iter().map(|p| p.id).collect();
        let exclude_migrated =
            flag_on(fenv, ContextRef::Account(root_account_id), "lti_asset_processor_tii_migration")
                .await?;
        let mhs = lti_db::find_message_handlers_for_proxies(
            pool,
            &proxy_ids,
            &["post_grades".to_string()],
            exclude_migrated,
        )
        .await?;
        items.extend(mhs.into_iter().map(Item::Lti2));
    }

    items.sort_by_key(Item::sort_key);
    items.truncate(MAX_POST_GRADES_TOOLS_PLUS_ONE);

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Item::Lti1(tool) => {
                let settings = lti_settings::parse_settings(tool.settings.as_deref())?;
                let name = lti_settings::label_for(&tool, &settings, Some("post_grades"), "en");
                let data_width =
                    lti_settings::extension_setting_prop(&tool, &settings, "post_grades", "launch_width");
                let data_height =
                    lti_settings::extension_setting_prop(&tool, &settings, "post_grades", "launch_height");
                out.push(json!({
                    "id": tool.id,
                    "data_url": format!(
                        "{base_url}/courses/{course_id}/external_tools/{}?display=borderless&launch_type=post_grades",
                        tool.id
                    ),
                    "name": name,
                    "type": "lti",
                    "data_width": data_width,
                    "data_height": data_height,
                }));
            }
            Item::Lti2(mh) => {
                out.push(json!({
                    "id": mh.id,
                    "data_url": format!(
                        "{base_url}/courses/{course_id}/lti/basic_lti_launch_request/{}?display=borderless",
                        mh.id
                    ),
                    "name": mh.resource_name,
                    "type": "lti",
                    "data_width": Value::Null,
                    "data_height": Value::Null,
                }));
            }
        }
    }
    Ok(out)
}

async fn course_allows_grade_publishing(pool: &canvas_db::PgPool) -> Result<bool, Fallback> {
    let Some((enabled, raw_settings)) = db::plugin_setting_with_yaml(pool, "grade_export").await? else {
        return Ok(false);
    };
    if !enabled {
        return Ok(false);
    }
    let format_type = raw_settings
        .as_deref()
        .and_then(|s| canvas_core::yaml::decode(s).ok())
        .and_then(|y| {
            y.get("format_type")
                .or_else(|| y.get(":format_type"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "instructure_csv".to_string());
    Ok(format_type == "instructure_csv")
}

// ---------------------------------------------------------------------------
// GET /courses/{course_id}/gradebook/submissions_upload/{assignment_id}
// ---------------------------------------------------------------------------

pub async fn show_submissions_upload(
    State(app): State<AppState>,
    Path((course_id, assignment_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| handle_show_submissions_upload(req, course_id, assignment_id, headers)).await
}

fn yaml_get<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Str(s) | Yaml::Symbol(s) if s == key => Some(v),
        _ => None,
    })
}

fn yaml_entries(v: &Yaml) -> Option<&[(Yaml, Yaml)]> {
    match v {
        Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e) => Some(e),
        _ => None,
    }
}

fn yaml_text(v: Option<&Yaml>) -> String {
    match v {
        Some(Yaml::Str(s) | Yaml::Symbol(s)) => s.clone(),
        Some(Yaml::Int(n)) => n.to_string(),
        Some(Yaml::Float(f)) => f.to_string(),
        Some(Yaml::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// `GradebooksController#show_submissions_upload` with the
/// `show_submissions_upload.html.erb` view and `Submission::UploadPresenter`.
async fn handle_show_submissions_upload(
    mut req: Req,
    raw_course_id: String,
    raw_assignment_id: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    use std::fmt::Write as _;
    let course_id = match crate::routes::courses::page_course_id(&req, &raw_course_id, &headers, None).await? {
        Ok(id) => id,
        Err(not_found) => return Ok(not_found),
    };
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, &["manage_grades"]).await?;
    if !ctx.can("manage_grades") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course_id, Some("grades"))));
    }
    // `.find(params[:assignment_id])` casts the param like `String#to_i`
    let assignment_id = crate::api::paginate::ruby_to_i(&raw_assignment_id);
    let pool = req.ctx.app.db.default_pool();
    let Some(asg) = canvas_db::speedgrader_rows::assignment_by_id(pool, assignment_id).await? else {
        return Err(crate::api::Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course_id, Some("grades"))));
    };
    if asg.context_type != "Course" || asg.context_id != course_id || asg.workflow_state == "deleted" {
        return Err(crate::api::Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course_id, Some("grades"))));
    }
    // `allows_gradebook_uploads?`: `!large_roster?`, a course setting that
    // defaults to the root account's `large_course_rosters?`
    let (course_raw, root_raw) = db::course_and_root_settings(pool, course_id)
        .await?
        .unwrap_or((None, None));
    let course_settings = Settings::parse(course_raw.as_deref());
    let large_roster = match course_settings.get("large_roster") {
        Some(_) => course_settings.truthy("large_roster"),
        None => Settings::parse(root_raw.as_deref()).truthy("large_course_rosters"),
    };
    if large_roster {
        let loc = format!("{}/courses/{course_id}/assignments/{}", shell.base_url, asg.id);
        let msg = "This course does not allow score uploads.";
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &loc, "error", msg, true);
    }
    let anonymize = crate::routes::speedgrader::common::anonymize_students(pool, &asg).await?;

    let l = shell.locale.as_str();
    let title = crate::i18n::t_inferred(
        l,
        "%{assignment}: Submissions Uploaded",
        &[("assignment", asg.title.as_deref().unwrap_or(""))],
    );
    let title_esc = html_escape(&title);
    let progress = db::latest_submission_reupload_progress(pool, assignment_id).await?;
    let state = progress.as_ref().map(|p| p.0.as_str());
    let finished = state == Some("completed");
    let failed = state == Some("failed");
    let pending = matches!(state, Some("queued" | "running"));

    // `(uid, anon_id, name, files, cid)`
    let mut comments: Vec<(String, String, String, Vec<(String, String, String)>, String)> = Vec::new();
    let mut ignored: Vec<String> = Vec::new();
    if finished {
        let raw = progress.as_ref().and_then(|p| p.1.as_deref()).unwrap_or("");
        let doc = crate::api::raised::yaml(raw)?;
        let Some(top) = yaml_entries(&doc) else {
            return Err(Fallback::nil_method("[]"));
        };
        let mut anon_by_uid: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
        if anonymize {
            for s in canvas_db::speedgrader_rows::submissions_for_assignment(pool, assignment_id).await? {
                if let Some(aid) = s.anonymous_id {
                    anon_by_uid.insert(s.user_id, aid);
                }
            }
        }
        if let Some(Yaml::Array(cs)) = yaml_get(top, "comments") {
            for c in cs {
                let Some(ce) = yaml_entries(c) else {
                    return Err(Fallback::nil_method("[]"));
                };
                let Some(sub) = yaml_get(ce, "submission").and_then(yaml_entries) else {
                    return Err(Fallback::nil_method("[]"));
                };
                let uid = yaml_text(yaml_get(sub, "user_id"));
                let mut anon_id = yaml_text(yaml_get(sub, "anonymous_id"));
                if anonymize && anon_id.is_empty() {
                    if let Ok(u) = uid.parse::<i64>() {
                        if let Some(found) = anon_by_uid.get(&u) {
                            anon_id = found.clone();
                        }
                    }
                }
                let name = if anonymize {
                    crate::i18n::t_inferred(l, "Anonymous Student", &[])
                } else {
                    yaml_text(yaml_get(sub, "user_name"))
                };
                let cid = yaml_text(yaml_get(ce, "id"));
                let mut files = Vec::new();
                if let Some(Yaml::Array(atts)) = yaml_get(ce, "attachments") {
                    for a in atts {
                        let Some(ae) = yaml_entries(a) else {
                            return Err(Fallback::nil_method("[]"));
                        };
                        files.push((
                            yaml_text(yaml_get(ae, "id")),
                            yaml_text(yaml_get(ae, "display_name")),
                            yaml_text(yaml_get(ae, "filename")),
                        ));
                    }
                }
                comments.push((uid, anon_id, name, files, cid));
            }
        }
        if let Some(Yaml::Array(fs)) = yaml_get(top, "ignored_files") {
            for f in fs {
                ignored.push(yaml_text(Some(f)));
            }
        }
    }

    let back_asg = html_escape(&crate::i18n::t_inferred(l, "Back to Assignment", &[]));
    let gb_lbl = html_escape(&crate::i18n::t_inferred(l, "Gradebook", &[]));
    let mut html = String::new();
    let _ = write!(
        html,
        "\n<div class=\"TopLinks\">\n  <a href=\"/courses/{course_id}/assignments/{assignment_id}\" class=\"btn\">\n    <i class=\"icon-arrow-left\"></i>\n    {back_asg}\n  </a>\n\n  <a href=\"/courses/{course_id}/gradebook\" class=\"btn\">\n    {gb_lbl}\n  </a>\n</div>\n\n"
    );
    if progress.is_none() {
        let no_up = html_escape(&crate::i18n::t_inferred(l, "No Submissions Have Been Uploaded", &[]));
        let no_up_p = html_escape(&crate::i18n::t_inferred(
            l,
            "To upload some submissions for this assignment, click on the \"Back to Assignment\" button above.",
            &[],
        ));
        let _ = write!(
            html,
            "  <div class=\"NoUploads\">\n    <div class=\"NoUploads__svg\"></div>\n\n    <h2 class=\"Heading\">{no_up}</h2>\n\n    <p>{no_up_p}</p>\n  </div>\n"
        );
    } else {
        let _ = write!(html, "  <h2 class=\"Heading\">{title_esc}</h2>\n");
    }
    if pending {
        let pend_msg = html_escape(&crate::i18n::t_inferred(
            l,
            "We are currently processing your files. This may take a while depending on the file size of the submissions.\nYou may navigate away from this screen and check back later by clicking on the \"View Upload Status\" link on\nthe assignment page, or refresh this page to see the status.\n",
            &[],
        ));
        let _ = write!(
            html,
            "  <div class=\"Alert ic-flash-info\">\n    <div class=\"ic-flash__icon\" aria-hidden=\"true\">\n      <i class=\"icon-info\"></i>\n    </div>\n\n    <p>{}</p>\n  </div>\n",
            pend_msg.trim_end_matches('\n')
        );
    } else if failed {
        let fail_msg = html_escape(&crate::i18n::t_inferred(
            l,
            "Oops, there was a problem re-uploading submissions. Check the zip file for issues and try again.",
            &[],
        ));
        let _ = write!(
            html,
            "  <div class=\"Alert ic-flash-error\">\n    <div class=\"ic-flash__icon\" aria-hidden=\"true\">\n      <i class=\"icon-no\"></i>\n    </div>\n\n    <p>{fail_msg}</p>\n  </div>\n"
        );
    } else if finished {
        let done_msg = html_escape(&crate::i18n::t_inferred(
            l,
            "Done! We took the files you uploaded and attached them with a short comment\nto each user's submission page for this assignment. The students will get a\nnotification that a new comment was added.\n",
            &[],
        ));
        let _ = write!(
            html,
            "  <div class=\"Alert ic-flash-success\">\n    <div class=\"ic-flash__icon\" aria-hidden=\"true\">\n      <i class=\"icon-check\"></i>\n    </div>\n\n    <p>{}</p>\n  </div>\n",
            done_msg.trim_end_matches('\n')
        );
        if !comments.is_empty() {
            let heading = html_escape(&crate::i18n::t_count_inferred(
                l,
                "(1) file was attached to the following user submission",
                "(%{count}) files were attached to the following user submissions",
                comments.len() as i64,
                &[],
            ));
            let stu_col = html_escape(&crate::i18n::t_inferred(l, "Student", &[]));
            let file_col = html_escape(&crate::i18n::t_inferred(l, "File", &[]));
            let _ = write!(
                html,
                "\n    <h3 class=\"Heading\">{heading}</h3>\n\n    <table class=\"ic-Table\" id=\"student-files\">\n      <thead>\n        <tr>\n          <th scope=\"col\">{stu_col}</th>\n          <th scope=\"col\">{file_col}</th>\n        </tr>\n      </thead>\n\n      <tbody>\n"
            );
            for (uid, anon_id, name, files, cid) in &comments {
                let (sub_href, dl_base) = if anonymize {
                    (
                        format!("/courses/{course_id}/gradebook/speed_grader?anonymous_id={anon_id}&amp;assignment_id={assignment_id}"),
                        format!("/courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{anon_id}"),
                    )
                } else {
                    let s = format!("/courses/{course_id}/assignments/{assignment_id}/submissions/{uid}");
                    (s.clone(), s)
                };
                let _ = write!(
                    html,
                    "          <tr>\n            <th scope=\"row\">\n              <a href=\"{sub_href}\">\n                {}\n              </a>\n            </th>\n\n            <td>\n",
                    html_escape(name)
                );
                let last = files.len().saturating_sub(1);
                for (i, (fid, display, filename)) in files.iter().enumerate() {
                    let renamed = filename != display;
                    let comma = if renamed || i == last { "" } else { "," };
                    let _ = write!(
                        html,
                        "\n                <a href=\"{dl_base}?comment_id={cid}&amp;download={fid}\">{}</a>{comma}\n",
                        html_escape(display)
                    );
                    if renamed {
                        let comma2 = if i == last { "" } else { "," };
                        let ren = html_escape(&crate::i18n::t_inferred(
                            l,
                            "renamed from %{filename}",
                            &[("filename", filename)],
                        ));
                        let _ = write!(html, "                  <small>({ren})</small>{comma2}\n");
                    }
                }
                html.push_str("            </td>\n          </tr>\n");
            }
            html.push_str("      </tbody>\n    </table>\n");
        }
        if !ignored.is_empty() {
            let heading = html_escape(&crate::i18n::t_count_inferred(
                l,
                "(1) file was ignored",
                "(%{count}) files were ignored",
                ignored.len() as i64,
                &[],
            ));
            let ign_msg = html_escape(&crate::i18n::t_inferred(
                l,
                "There were some files we didn't know what to do with. They have not been\nadded to anyone's submission page.\n",
                &[],
            ));
            let _ = write!(
                html,
                "\n    <h3 class=\"Heading\">{heading}</h3>\n\n    <p>{}</p>\n\n    <ul id=\"ignored-files\">\n",
                ign_msg.trim_end_matches('\n')
            );
            for f in &ignored {
                // `ignored_file.match(/\/([^\/]*)\z/)[1]`
                let Some(pos) = f.rfind('/') else {
                    return Err(Fallback::nil_method("[]"));
                };
                let _ = write!(html, "      <li>{}</li>\n", html_escape(&f[pos + 1..]));
            }
            html.push_str("    </ul>\n");
        }
    }

    let page = ctx.page(Page {
        title: Some(title),
        css_bundles: vec!["show_submissions_upload"],
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.grades", "Grades", &[]),
            format!("/courses/{course_id}/grades"),
        )],
        active_tab: Some("grades".into()),
        context_in_env: true,
        js_env_from_view: true,
        content: html,
        ..Default::default()
    });
    page::render(&req, &shell, page).await
}

/// Exact URL from `config/locales/community.csv` (`instructor_import_grades`),
/// which Rails loads into `I18n.load_path` overriding `config/locales/*.yml`.
pub(super) fn instructor_import_grades_url(locale: &str) -> &'static str {
    let base = locale.split('-').next().unwrap_or(locale);
    match locale {
        "pt-BR" => "https://community.canvaslms.com/t5/Guia-do-Instrutor/Como-importar-notas-no-Boletim/ta-p/2662",
        "zh-Hans" => "https://community.canvaslms.com/t5/%E6%8C%87%E5%8D%97%E4%B8%AD%E6%96%87%E7%89%88-%E8%AE%B2%E5%B8%88%E6%8C%87%E5%8D%97-instructor/%E6%88%91%E5%A6%82%E4%BD%95%E5%9C%A8%E8%AF%84%E5%88%86%E5%86%8C-Gradebook-%E4%B8%AD%E5%AF%BC%E5%85%A5%E8%AF%84%E5%88%86/ta-p/440592",
        _ => match base {
            "da" => "https://community.canvaslms.com/t5/Dansk-Instrukt%C3%B8r-Guide/Hvordan-importerer-jeg-karakterer-i-Karakteroversigten/ta-p/440166",
            "es" => "https://community.canvaslms.com/t5/Gu%C3%ADa-del-Instructor/C%C3%B3mo-importo-las-calificaciones-del-Libro-de-calificaciones/ta-p/2268",
            "fr" => "https://community.canvaslms.com/t5/Francais-Guide-de-l-instructeur/Comment-importer-les-notes-dans-le-relev%C3%A9-de-notes/ta-p/439272",
            "nl" => "https://community.canvaslms.com/t5/Nederlands-Instructeur-Gids/Hoe-importeer-ik-cijfers-in-de-Cijferlijst/ta-p/439903",
            "no" | "nb" => "https://community.canvaslms.com/t5/Norsk-Instrukt%C3%B8r-Guiden/Hvordan-importerer-jeg-karakterer-i-karakteroversikten/ta-p/441149",
            "sv" => "https://community.canvaslms.com/t5/Svenska-Instrukt%C3%B6r-Guide/Hur-importerar-jag-omd%C3%B6men-i-bed%C3%B6mnings%C3%B6versikten/ta-p/441990",
            "cy" => "https://community.canvaslms.com/t5/Gymraeg-Canllaw-Addysgwyr/Sut-ydw-i-n-mewngludo-graddau-yn-y-Llyfr-Graddau/ta-p/441792",
            _ => "https://community.canvaslms.com/t5/Instructor-Guide/How-do-I-import-grades-in-the-Gradebook/ta-p/807",
        },
    }
}
