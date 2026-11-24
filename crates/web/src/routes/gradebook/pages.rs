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
    json_to_yaml, parse_id, progress_json, set_user_preference, yaml_to_json,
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
    req: Request,
) -> Response {
    page::serve(app, req, move |req| handle_gradebook_show(req, course_id)).await
}

fn masked_csrf(token: &canvas_core::csrf::Raw) -> String {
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
    if version != Some(2) {
        return Err(Fallback("grading standard version != 2"));
    }
    let raw = raw.unwrap_or("");
    let val = yaml::decode(raw).map_err(|_| Fallback("grading standard YAML"))?;
    let arr = val.as_array().ok_or(Fallback("grading standard data array"))?;
    let mut out = Vec::with_capacity(arr.len());
    for row in arr {
        let pair = row.as_array().ok_or(Fallback("grading standard pair"))?;
        if pair.len() != 2 {
            return Err(Fallback("grading standard pair len"));
        }
        let name = pair[0].as_str().ok_or(Fallback("grading standard name"))?;
        let num = match &pair[1] {
            Yaml::Int(n) => json!(n),
            Yaml::Float(f) => json!(f),
            Yaml::BigDecimal(s) => {
                let v = yaml::parse_bigdecimal(s)
                    .map_err(|_| Fallback("grading standard bigdecimal"))?;
                json!(v)
            }
            _ => return Err(Fallback("grading standard value")),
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
    let scaling = if row.scaling_factor.fract() == 0.0 {
        format!("{:.1}", row.scaling_factor)
    } else {
        format!("{}", row.scaling_factor)
    };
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
        "scaling_factor": scaling,
    }))
}

fn late_policy_as_json(lp: &LatePolicyRow) -> Value {
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    let fmt_dec = |v: f64| -> String {
        if v.fract() == 0.0 {
            format!("{:.1}", v)
        } else {
            let s = format!("{:.2}", v);
            let trimmed = s.trim_end_matches('0');
            if trimmed.ends_with('.') {
                format!("{trimmed}0")
            } else {
                trimmed.to_string()
            }
        }
    };
    json!({
        "id": lp.id,
        "course_id": lp.course_id,
        "missing_submission_deduction_enabled": lp.missing_submission_deduction_enabled,
        "missing_submission_deduction": fmt_dec(lp.missing_submission_deduction),
        "late_submission_deduction_enabled": lp.late_submission_deduction_enabled,
        "late_submission_deduction": fmt_dec(lp.late_submission_deduction),
        "late_submission_interval": lp.late_submission_interval,
        "late_submission_minimum_percent_enabled": lp.late_submission_minimum_percent_enabled,
        "late_submission_minimum_percent": fmt_dec(lp.late_submission_minimum_percent),
        "created_at": t(lp.created_at),
        "updated_at": t(lp.updated_at),
        "root_account_id": lp.root_account_id,
    })
}

fn custom_grade_status_as_json(s: &CustomGradeStatusRow) -> Value {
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
    now: chrono::NaiveDateTime,
) -> Result<Value, Fallback> {
    let close = p
        .close_date
        .ok_or(Fallback("grading period without close_date"))?;
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    Ok(json!({
        "id": p.id.to_string(),
        "grading_period_group_id": p.grading_period_group_id.to_string(),
        "start_date": t(p.start_date),
        "end_date": t(p.end_date),
        "close_date": t(close),
        "weight": p.weight,
        "title": p.title,
        "permissions": {
            "read": can_read,
            "create": can_create,
            "update": can_manage,
            "delete": can_manage,
        },
        "is_closed": now > close,
    }))
}

fn grading_period_group_json(
    g: &GradingPeriodGroupRow,
    periods: Vec<Value>,
) -> Value {
    let t = |dt: chrono::NaiveDateTime| crate::api::json::time(dt.and_utc());
    json!({
        "id": g.id,
        "title": g.title,
        "weighted": g.weighted,
        "display_totals_for_all_grading_periods": g.display_totals_for_all_grading_periods,
        "account_id": g.account_id,
        "course_id": g.course_id,
        "workflow_state": g.workflow_state,
        "created_at": t(g.created_at),
        "updated_at": t(g.updated_at),
        "grading_periods": periods,
    })
}

fn section_json(s: &VisibleSectionRow, include_sis: bool) -> Value {
    let opt_t = |d: Option<chrono::NaiveDateTime>| d.map(|dt| crate::api::json::time(dt.and_utc()));
    let mut m = Map::new();
    m.insert("id".into(), json!(s.id));
    m.insert("course_id".into(), json!(s.course_id));
    m.insert("name".into(), json!(s.name));
    m.insert("start_at".into(), json!(opt_t(s.start_at)));
    m.insert("end_at".into(), json!(opt_t(s.end_at)));
    m.insert("created_at".into(), json!(crate::api::json::time(s.created_at.and_utc())));
    m.insert(
        "restrict_enrollments_to_section_dates".into(),
        json!(s.restrict_enrollments_to_section_dates),
    );
    m.insert("nonxlist_course_id".into(), json!(s.nonxlist_course_id));
    if include_sis {
        m.insert("sis_section_id".into(), json!(s.sis_source_id));
        m.insert("sis_course_id".into(), Value::Null);
        m.insert("integration_id".into(), json!(s.integration_id));
        m.insert("sis_import_id".into(), Value::Null);
    }
    Value::Object(m)
}

async fn flag_on(fenv: &FlagEnv<'_>, target_ref: ContextRef, flag: &str) -> Result<bool, Fallback> {
    let Some(t) = Target::load(fenv, target_ref)
        .await
        .map_err(|_| Fallback("flag target"))?
    else {
        return Ok(false);
    };
    fenv.feature_enabled(&t, flag)
        .await
        .map_err(|_| Fallback("flag eval"))
}

fn restrict_quantitative_data(
    course_settings: &Settings,
    account_chain: &[(i64, Option<String>)],
    can_manage_grades: bool,
    restrict_flag_on: bool,
) -> bool {
    if can_manage_grades {
        return false;
    }
    if !restrict_flag_on {
        return false;
    }
    let course_val = course_settings.truthy("restrict_quantitative_data");
    if course_val {
        return true;
    }
    account_chain.iter().any(|(_, raw)| {
        let s = Settings::parse(raw.as_deref());
        s.truthy("restrict_quantitative_data")
    })
}

async fn handle_gradebook_show(req: Req, raw_course_id: String) -> Result<Response, Fallback> {
    if raw_course_id.contains('.') {
        return Err(Fallback("gradebooks#show format suffix"));
    }
    let course_id = parse_id(&raw_course_id).ok_or(Fallback("invalid course_id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, SHOW_RIGHTS).await?;
    if !(ctx.can("manage_grades") || ctx.can("view_all_grades")) {
        return Err(Fallback("gradebooks#show unauthorized HTML"));
    }

    let pool = req.ctx.app.db.default_pool();
    let course = db::find_course_by_id(pool, course_id)
        .await?
        .ok_or(Fallback("course missing"))?;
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
            set_user_preference(pool, me, "gradebook_settings", &course_sub, Some(&y), now).await?;
        }
        if req_view == "learning_mastery" && outcome_gradebook_enabled {
            return Err(Fallback("gradebooks#show learning_mastery view"));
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
        return Err(Fallback("gradebooks#show enhanced individual gradebook"));
    }

    let course_settings_pref =
        get_gradebook_settings_map(pool, me, &PrefSubKey::Int(course_gid)).await?;
    if course_settings_pref
        .get("gradebook_view")
        .and_then(Value::as_str)
        == Some("learning_mastery")
        && outcome_gradebook_enabled
    {
        return Err(Fallback("gradebooks#show learning_mastery view"));
    }

    // Check fallbacks for rare features on default gradebook
    let last_csv = db::last_gradebook_csv(pool, course.id, me).await?;
    if last_csv.as_ref().is_some_and(|(c, _)| c.attachment_id.is_some()) {
        return Err(Fallback("gradebooks#show with exported CSV attachment"));
    }
    let account_chain = db::account_chain_settings(pool, course.account_id).await?;
    let account_chain_ids: Vec<i64> = account_chain.iter().map(|(id, _)| *id).collect();
    if db::has_post_grades_lti_tools(pool, course.id, &account_chain_ids).await? {
        return Err(Fallback("gradebooks#show with post_grades LTI tools"));
    }
    // Note: `performance_improvements_for_gradebook` flag is on by default in Canvas,
    // while `Services::PlatformServiceGradebook.use_graphql?` is false unless configured
    // via private DynamicSettings (`platform_service_gradebook.yml`, default `{}`).
    if db::plugin_setting_enabled(pool, "grade_export").await? {
        return Err(Fallback("gradebooks#show grade_export plugin enabled"));
    }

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

    let gp_is_account_owned = gp_group.as_ref().is_some_and(|g| g.account_id.is_some());
    if gp_is_account_owned {
        // Account-level grading period permissions check `account.grants_right?(user, :manage)`
        return Err(Fallback("gradebooks#show account-level grading periods"));
    }
    let mut active_gps_json = Vec::with_capacity(gp_rows.len());
    for p in &gp_rows {
        active_gps_json.push(period_json(
            p,
            ctx.can("read"),
            ctx.can("manage"),
            false,
            now,
        )?);
    }
    let gp_set_json = gp_group
        .as_ref()
        .map(|g| grading_period_group_json(g, active_gps_json.clone()));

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
    let course_default_std = match course.grading_standard_id {
        Some(sid) if sid > 0 => db::find_grading_standard(pool, sid).await?,
        _ => None,
    };
    let (default_std_data, default_std_points, default_std_scale) = match &course_default_std {
        Some(s) => (
            parse_standard_data_json(s.data.as_deref(), s.version)?,
            s.points_based,
            if s.scaling_factor.fract() == 0.0 {
                format!("{:.1}", s.scaling_factor)
            } else {
                format!("{}", s.scaling_factor)
            },
        ),
        None => (default_standard_data_json(), false, "1.0".to_string()),
    };
    let grading_standard_enabled = course.grading_standard_id.is_some();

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
    let include_sis = ctx.can("read_sis") || ctx.can("manage_sis");
    let sections_val: Vec<Value> = visible_sections
        .iter()
        .map(|s| section_json(s, include_sis))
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
        Some((_, p)) => Some(progress_json(p, &shell.base_url)?),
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
        && !gp_group.as_ref().is_some_and(|g| g.weighted);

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
    let restrict_quant_flag = flag_on(&fenv, course_ref, "restrict_quantitative_data").await?;
    let restrict_quant = restrict_quantitative_data(
        &course_settings_parsed,
        &account_chain,
        gradebook_is_editable,
        restrict_quant_flag,
    );
    let rubric_ie = flag_on(&fenv, course_ref, "enhanced_rubrics").await?
        && flag_on(&fenv, course_ref, "rubric_assessment_import_export").await?;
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
    gb_options.insert("attachment".into(), Value::Null);
    gb_options.insert("attachment_url".into(), Value::Null);
    gb_options.insert(
        "change_gradebook_version_url".into(),
        json!(format!("{base}/courses/{cid}/gradebook/change_gradebook_version?version=2")),
    );
    gb_options.insert("colors".into(), Value::Object(colors_map));
    gb_options.insert("context_allows_gradebook_uploads".into(), json!(allows_uploads_and_sg));
    gb_options.insert("context_code".into(), json!(format!("course_{cid}")));
    gb_options.insert("context_id".into(), json!(cid.to_string()));
    gb_options.insert("context_sis_id".into(), json!(course.sis_source_id));
    gb_options.insert("context_url".into(), json!(format!("{base}/courses/{cid}")));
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
        json!(format!("{base}/courses/{cid}/assignments/%7B%7B%20assignment_id%20%7D%7D/submissions?zip=1")),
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
    gb_options.insert("post_grades_feature".into(), json!(false));
    gb_options.insert("post_grades_enhanced_modal".into(), json!(post_grades_enhanced));
    gb_options.insert("post_grades_ltis".into(), json!([]));
    gb_options.insert("post_manually".into(), json!(post_manually));
    gb_options.insert("proxy_submissions_allowed".into(), json!(proxy_uploads));
    gb_options.insert("publish_to_sis_enabled".into(), json!(false));
    gb_options.insert(
        "publish_to_sis_url".into(),
        json!(format!("{base}/courses/{cid}/settings#tab-grade-publishing")),
    );
    gb_options.insert(
        "re_upload_submissions_url".into(),
        json!(format!("{base}/courses/{cid}/gradebook/submissions_upload/%7B%7B%20assignment_id%20%7D%7D")),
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

    let instui_nav = shell.flag(Owner::Root, "instui_nav");
    let no_kb = shell.flag(Owner::User, "disable_keyboard_shortcuts");
    let csrf = masked_csrf(&req.ctx.csrf.token);
    let content = render_gradebook_body(base, cid, instui_nav, no_kb, msg_observers, &csrf)?;

    let course_name = course.name.as_deref().unwrap_or("");
    let mut page = Page {
        title: Some(format!("Gradebook - {course_name}")),
        js_bundles: vec!["gradebook", "submission_download"],
        css_bundles: vec!["slickgrid", "gradebook"],
        env,
        body_classes: vec!["gradebook", "full-width"],
        crumbs: vec![Crumb::link("Grades", format!("/courses/{cid}/grades"))],
        active_tab: Some("grades"),
        context_in_env: true,
        content,
        prefetches,
        collapse_course_menu: true,
        ..Default::default()
    };
    page = ctx.page(page);
    page::render(&req, &shell, page).await
}

fn render_gradebook_body(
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
        "<button id=\"keyboard-shortcuts\" class=\"Button--icon-action Button--active\" type=\"button\" style=\"margin-right: 12px\">\n  <span class=\"screenreader-only\">Keyboard Shortcuts</span>\n  <i class=\"icon-keyboard-shortcuts\"></i>\n</button>\n"
    } else {
        ""
    };
    let msg_observers_span = if show_msg_observers {
        "\n  <span data-component=\"MessageStudentsWithObserversModal\"></span>"
    } else {
        ""
    };
    let csrf_esc = html_escape(csrf_token);
    Ok(format!(
        r#"{kb_div}<div id="gradebook_wrapper">
  <h1 class="screenreader-only">Gradebook</h1>

  <div class="assignment-gradebook-container">
    <div class="accessibility_warning">
      <a id="accessibility_warning" class="screenreader-only" href="{base}/courses/{cid}/gradebook/change_gradebook_version?version=srgb">Warning: For improved accessibility, please click here to use the Individual View Gradebook.</a>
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
  <form id="message_assignment_recipients" action="{base}/conversations" accept-charset="UTF-8" method="post"><input type="hidden" name="authenticity_token" value="{csrf_esc}" autocomplete="off" />
    <input type="hidden" name="recipients" id="recipients" value="" class="recipient_ids" autocomplete="off" />
    <input type="hidden" name="group_conversation" id="group_conversation" value="true" autocomplete="off" />
    <input type="hidden" name="bulk_message" id="bulk_message" value="true" autocomplete="off" />
    <input type="hidden" name="context_code" id="context_code" value="" autocomplete="off" />
    <input type="hidden" name="mode" id="mode" value="async" autocomplete="off" />
    <h2>Message students who...</h2>
    <div style="margin-bottom: 15px;">
      for <span class="asset_title">&nbsp;</span>
    </div>
    <div style="margin-bottom: 10px;">
      <select class="message_types" aria-label="Message Type">
      </select>
      <span class="cutoff_holder">
        <input type="text" class="cutoff_score" style="width: 3em;" aria-label="cutoff score" aria-describedby="out_of" />
        <span class="out_of" id="out_of">
          out of <span class="points_possible">&nbsp;</span>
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
          <label for="subject">Subject:</label>
          <input type="text" name="subject" id="subject" value="" style="width: 90%;" />
        </td>
      </tr>
      <tr>
        <td style="font-weight: bold;" colspan="2">
          <label for="body">Message:</label>
          <textarea name="body" id="body" style="width: 90%; height: 100px;"></textarea>
        </td>
      </tr>
    </table>
    <div class="button-container">
      <button class="Button cancel_button">Cancel</button>
      <button type="submit" class="Button Button--primary send_button">Send Message</button>
    </div>
</form></div>
      <div id="download_submissions_dialog" style="display: none;">
  <i class="icon-download" aria-hidden="true"></i> <strong>Your student submissions are being gathered</strong> and compressed into a zip file. This may take some time, depending on the size and number of submission files.
  <div class="progress" style="margin: 10px 5px;">
  </div>
  <div class="status_box" style="text-align: center;">
    <img style="visibility: hidden;" class="status_loader" alt="Loading" src="{loader_img}" />&nbsp;<span class="status">Gathering Files...</span>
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
    page::serve(app, req, move |req| {
        handle_gradebook_history_page(req, course_id)
    })
    .await
}

async fn handle_gradebook_history_page(req: Req, raw_course_id: String) -> Result<Response, Fallback> {
    if raw_course_id.contains('.') {
        return Err(Fallback("gradebooks#history format suffix"));
    }
    let course_id = parse_id(&raw_course_id).ok_or(Fallback("invalid course_id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, &["manage_grades", "view_all_grades"]).await?;
    if !(ctx.can("manage_grades") || ctx.can("view_all_grades")) {
        return Err(Fallback("gradebooks#history unauthorized HTML"));
    }

    let pool = req.ctx.app.db.default_pool();
    let course = db::find_course_by_id(pool, course_id)
        .await?
        .ok_or(Fallback("course missing"))?;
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

    let page = ctx.page(Page {
        title: Some("Gradebook History".into()),
        js_bundles: vec!["gradebook_history"],
        env,
        body_classes: vec!["full-width", "padless-content"],
        crumbs: vec![Crumb::link(
            "Gradebook History",
            format!("/courses/{}/gradebook/history", course.id),
        )],
        active_tab: Some("grades"),
        context_in_env: true,
        content: String::new(),
        ..Default::default()
    });
    page::render(&req, &shell, page).await
}

// ---------------------------------------------------------------------------
// GET /courses/{course_id}/grades (`gradebooks#grade_summary` — teacher redirect)
// ---------------------------------------------------------------------------

pub async fn grade_summary_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| handle_grade_summary_index(req, course_id)).await
}

async fn handle_grade_summary_index(req: Req, raw_course_id: String) -> Result<Response, Fallback> {
    if raw_course_id.contains('.') {
        return Err(Fallback("gradebooks#grade_summary format suffix"));
    }
    let course_id = parse_id(&raw_course_id).ok_or(Fallback("invalid course_id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, &["manage_grades", "view_all_grades"]).await?;
    if ctx.can("manage_grades") || ctx.can("view_all_grades") {
        // `GradeSummaryPresenter#user_needs_redirection?`
        return Ok(found(&format!("{}/courses/{course_id}/gradebook", shell.base_url)));
    }
    Err(Fallback("gradebooks#grade_summary student HTML view"))
}

// ---------------------------------------------------------------------------
// GET /courses/{course_id}/gradebook_uploads/new & /gradebook_uploads (36 reqs)
// ---------------------------------------------------------------------------

pub async fn gradebook_uploads_new(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| handle_gradebook_uploads_new(req, course_id)).await
}

async fn handle_gradebook_uploads_new(
    req: Req,
    raw_course_id: String,
) -> Result<Response, Fallback> {
    if raw_course_id.contains('.') {
        return Err(Fallback("gradebook_uploads#new format suffix"));
    }
    let course_id = parse_id(&raw_course_id).ok_or(Fallback("invalid course_id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, &["manage_grades"]).await?;
    if !ctx.can("manage_grades") {
        return Err(Fallback("gradebook_uploads#new unauthorized HTML"));
    }

    let pool = req.ctx.app.db.default_pool();
    let now = req.ctx.clock.now_naive();
    if let Some(prev) = db::find_gradebook_upload(pool, course_id, shell.user.id).await? {
        let stale = (now - prev.created_at).num_minutes() >= 60
            || prev.progress_workflow_state.as_deref() == Some("failed");
        if stale {
            db::delete_gradebook_upload(pool, prev.id).await?;
        } else {
            return Ok(found(&format!(
                "{}/courses/{course_id}/gradebook_upload",
                shell.base_url
            )));
        }
    }

    let course_name = ctx.course.name.as_deref().unwrap_or("");
    let title = format!("Upload Gradebook: {course_name}");
    let instui_nav = shell.flag(Owner::Root, "instui_nav");
    let crumbs = if instui_nav {
        vec![
            Crumb::link("Grades", format!("/courses/{course_id}/grades")),
            Crumb::text("Import"),
        ]
    } else {
        vec![]
    };
    let heading = if instui_nav {
        "<h1 class=\"ic-Action-header__Heading ic-Action-header-title\">Import</h1>".to_string()
    } else {
        format!(
            "<h1 class=\"ic-Action-header__Heading\">{}</h1>",
            html_escape(&title)
        )
    };
    let csrf = masked_csrf(&req.ctx.csrf.token);
    let csrf_esc = html_escape(&csrf);
    let content = format!(
        r#"<div class="grid-row">
  <div class="col-xs-12 col-md-8">

    <div class="ic-Action-header" style="margin-bottom: 2.25rem">
      <div class="ic-Action-header__Primary">
      {heading}
      </div>
    </div>

    <form class="ic-Form-group" title="Choose a CSV file to upload:" id="new_gradebook_upload" enctype="multipart/form-data" action="/courses/{course_id}/gradebook_uploads" accept-charset="UTF-8" method="post"><input type="hidden" name="authenticity_token" value="{csrf_esc}" autocomplete="off" />
      <p style="margin-top: 0">
        <a class="icon-question" target="_blank" href="https://community.canvaslms.com/t5/Instructor-Guide/How-do-I-import-grades-in-the-Gradebook/ta-p/807">What should the CSV file look like?</a>
      </p>
      <div class="ic-Form-control">
        <label class="ic-Label" for="gradebook_upload_uploaded_data">Choose a CSV file to upload:</label>
        <input class="ic-Input" type="file" name="gradebook_upload[uploaded_data]" id="gradebook_upload_uploaded_data" />
      </div>

      <div class="ic-Form-actions">
        <input type="submit" name="commit" value="Upload Data" class="Button Button--primary" data-disable-with="Upload Data" />
      </div>
</form>  </div>
</div>"#
    );

    let page = ctx.page(Page {
        title: Some(title),
        crumbs,
        context_in_env: true,
        content,
        ..Default::default()
    });
    page::render(&req, &shell, page).await
}
