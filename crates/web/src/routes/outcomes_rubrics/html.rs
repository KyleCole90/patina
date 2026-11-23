//! HTML page handlers for `outcomes-rubrics`:
//! - `GET /courses/{course_id}/outcomes` (`outcomes#index`)
//! - `GET /accounts/{account_id}/outcomes` (`outcomes#index`)
//! - `GET /courses/{course_id}/rubrics` (`rubrics#index`, `enhanced_rubrics` fast path)
//! - `GET /accounts/{account_id}/rubrics` (`rubrics#index`, `enhanced_rubrics` fast path)
//! - `GET /courses/{course_id}/rubrics/{id}` (`rubrics#show`, `enhanced_rubrics` fast path)

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::feature_flags::ContextRef;
use canvas_db::outcomes_rubrics_rows::{
    self as db, LearningOutcomeGroupRow, OutcomeCalculationMethodRow, OutcomeProficiencyRatingRow,
};
use canvas_db::outcomes_rubrics_writes as writes;
use canvas_flags::{Env as FlagEnv, Target};
use serde_json::{Map, Value, json};

use super::common::{json_number_f64, outcome_group_json};
use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::insert_tutorial_js_env;
use crate::page::nav::{self, TabId};
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, AccountShell, CourseShell, Crumb, Page, Req, Shell};

const COURSE_OUTCOMES_RIGHTS: &[&str] = &[
    "read",
    "manage",
    "read_as_admin",
    "manage_files_add",
    "manage_files_edit",
    "manage_outcomes",
    "manage_rubrics",
    "read_rubrics",
    "manage_courses_admin",
    "import_outcomes",
    "manage_proficiency_scales",
    "manage_proficiency_calculations",
];

const ACCOUNT_OUTCOMES_RIGHTS: &[&str] = &[
    "read",
    "manage_files_add",
    "manage_files_edit",
    "manage_outcomes",
    "manage_rubrics",
    "read_rubrics",
    "manage_courses_admin",
    "import_outcomes",
    "manage_proficiency_scales",
    "manage_proficiency_calculations",
];

pub async fn course_outcomes_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| course_outcomes_page(req, course_id)).await
}

pub async fn account_outcomes_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| account_outcomes_page(req, account_id)).await
}

pub async fn course_rubrics_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| course_rubrics_page(req, course_id, false)).await
}

pub async fn course_rubrics_show(
    State(app): State<AppState>,
    Path((course_id, _id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| course_rubrics_page(req, course_id, true)).await
}

pub async fn account_rubrics_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| account_rubrics_page(req, account_id)).await
}

fn flag_env<'a>(req: &'a Req, shell: &'a Shell) -> FlagEnv<'a> {
    FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    }
}

async fn load_account_target(fenv: &FlagEnv<'_>, id: i64) -> Result<Target, Fallback> {
    Target::account(fenv, id)
        .await
        .map_err(|_| Fallback("feature flag target load error"))
}

async fn flag_on_target(fenv: &FlagEnv<'_>, target: &Target, name: &str) -> Result<bool, Fallback> {
    fenv.feature_enabled(target, name)
        .await
        .map_err(|_| Fallback("feature flag query error"))
}

async fn flag_on(fenv: &FlagEnv<'_>, target_ref: ContextRef, name: &str) -> Result<bool, Fallback> {
    let Some(target) = Target::load(fenv, target_ref)
        .await
        .map_err(|_| Fallback("feature flag query error"))?
    else {
        return Ok(false);
    };
    flag_on_target(fenv, &target, name).await
}

async fn ensure_root_outcome_group(
    req: &Req,
    context_type: &str,
    context_id: i64,
    name: &str,
    root_account_id: i64,
) -> Result<LearningOutcomeGroupRow, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    if let Some(g) = db::find_root_outcome_group(pool, Some((context_type, context_id))).await? {
        return Ok(g);
    }
    Ok(writes::create_outcome_group(
        pool,
        Some((context_type, context_id)),
        None,
        None,
        name,
        None,
        None,
        root_account_id,
        req.ctx.clock.now_naive(),
    )
    .await?)
}

fn proficiency_as_json(ratings: &[OutcomeProficiencyRatingRow]) -> Value {
    let arr: Vec<Value> = ratings
        .iter()
        .map(|r| {
            let mut m = Map::new();
            m.insert("description".into(), Value::String(r.description.clone()));
            m.insert("points".into(), json_number_f64(r.points));
            m.insert("mastery".into(), json!(r.mastery));
            m.insert("color".into(), Value::String(r.color.clone()));
            Value::Object(m)
        })
        .collect();
    json!({ "ratings": arr })
}

fn calc_method_as_json(m: &OutcomeCalculationMethodRow) -> Value {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(m.id));
    obj.insert("context_id".into(), json!(m.context_id));
    obj.insert("context_type".into(), Value::String(m.context_type.clone()));
    obj.insert("calculation_method".into(), Value::String(m.calculation_method.clone()));
    obj.insert(
        "calculation_int".into(),
        m.calculation_int.map(|n| json!(n)).unwrap_or(Value::Null),
    );
    Value::Object(obj)
}

async fn insert_mastery_scales_js_env(
    env: &mut Map<String, Value>,
    req: &Req,
    mastery_scales: bool,
    context_type: &str,
    context_id: i64,
    account_id: i64,
) -> Result<(), Fallback> {
    if !mastery_scales {
        return Ok(());
    }
    let pool = req.ctx.app.db.default_pool();
    let chain = db::account_chain_ids(pool, account_id).await?;

    // Resolve outcome_proficiency
    let mut prof_json = Value::Null;
    if context_type == "Course" {
        if let Some(p) = db::find_outcome_proficiency(pool, "Course", context_id, true).await? {
            let ratings = db::proficiency_ratings(pool, p.id).await?;
            prof_json = proficiency_as_json(&ratings);
        }
    }
    if prof_json.is_null() {
        for &aid in &chain {
            if let Some(p) = db::find_outcome_proficiency(pool, "Account", aid, true).await? {
                let ratings = db::proficiency_ratings(pool, p.id).await?;
                prof_json = proficiency_as_json(&ratings);
                break;
            }
        }
    }
    if prof_json.is_null() {
        return Err(Fallback("OutcomeProficiency.find_or_create_default!"));
    }

    // Resolve outcome_calculation_method
    let mut calc_json = Value::Null;
    if context_type == "Course" {
        if let Some(cm) = db::find_outcome_calculation_method(pool, "Course", context_id).await? {
            calc_json = calc_method_as_json(&cm);
        }
    }
    if calc_json.is_null() {
        for &aid in &chain {
            if let Some(cm) = db::find_outcome_calculation_method(pool, "Account", aid).await? {
                calc_json = calc_method_as_json(&cm);
                break;
            }
        }
    }
    if calc_json.is_null() {
        return Err(Fallback("OutcomeCalculationMethod.find_or_create_default!"));
    }

    env.insert("ACCOUNT_LEVEL_MASTERY_SCALES".into(), json!(true));
    env.insert(
        "MASTERY_SCALE".into(),
        json!({
            "outcome_proficiency": prof_json,
            "outcome_calculation_method": calc_json,
        }),
    );
    Ok(())
}

fn outcomes_index_content(improved: bool, mastery_scales: bool) -> (Vec<&'static str>, Vec<&'static str>, String) {
    let mut css = vec!["tinymce"];
    let mut js = Vec::new();
    if improved {
        css.push("improved_outcomes_management");
    } else {
        css.push("learning_outcomes");
        js.push("learning_outcomes");
    }
    let body = if improved || mastery_scales {
        css.push("proficiency_table");
        js.push("outcome_management");
        "<h1 class=\"screenreader-only\">Learning Outcomes</h1>\n\n\n\n    <div id=\"outcome_management\"></div>\n    <div id=\"outcomes\" style=\"display: none;\"></div>\n".to_string()
    } else {
        "<h1 class=\"screenreader-only\">Learning Outcomes</h1>\n\n\n\n  <div id=\"outcomes\"></div>\n".to_string()
    };
    (css, js, body)
}

async fn course_outcomes_page(req: Req, raw_course: String) -> Result<Response, Fallback> {
    let course_id: i64 = raw_course.parse().map_err(|_| Fallback("non-numeric id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, COURSE_OUTCOMES_RIGHTS).await?;
    if !ctx.can("read") {
        return Err(Fallback("outcomes#index unauthorized"));
    }
    if !ctx.tab_enabled(nav::TAB_OUTCOMES) {
        return Err(Fallback("outcomes tab disabled"));
    }

    let pool = req.ctx.app.db.default_pool();
    let fenv = flag_env(&req, &shell);
    let root_group = ensure_root_outcome_group(
        &req,
        "Course",
        course_id,
        ctx.course.name.as_deref().unwrap_or("ROOT"),
        ctx.course.root_account_id,
    )
    .await?;

    let mut env = Map::new();
    // before_action :rce_js_env
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: true,
            context: RceContext::Course {
                account_id: ctx.course.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled: ctx.tab_enabled(nav::TAB_FILES),
            },
            account_chain: None,
        },
    )
    .await?;

    let root_group_json = outcome_group_json(&root_group, None, ctx.can("manage_outcomes"), false);
    let lmgb_student_reporting = flag_on(&fenv, ContextRef::Course(course_id), "lmgb_student_reporting").await?;

    env.insert("ROOT_OUTCOME_GROUP".into(), root_group_json);
    env.insert("CONTEXT_URL_ROOT".into(), Value::String(format!("/courses/{course_id}")));
    env.insert(
        "ACCOUNT_CHAIN_URL".into(),
        Value::String(format!("/api/v1/courses/{course_id}/account_chain")),
    );
    env.insert("STATE_STANDARDS_URL".into(), Value::Null);
    env.insert("GLOBAL_ROOT_OUTCOME_GROUP_ID".into(), Value::Null);
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "manage_outcomes": ctx.can("manage_outcomes"),
            "manage_rubrics": ctx.can("manage_rubrics"),
            "can_manage_courses": ctx.can("manage_courses_admin"),
            "import_outcomes": ctx.can("import_outcomes"),
            "manage_proficiency_scales": ctx.can("manage_proficiency_scales"),
            "manage_proficiency_calculations": ctx.can("manage_proficiency_calculations"),
        }),
    );
    let site_admin_t = load_account_target(&fenv, shell.site_admin).await?;
    let root_t = load_account_target(&fenv, ctx.course.root_account_id).await?;
    env.insert(
        "OUTCOMES_FRIENDLY_DESCRIPTION".into(),
        json!(flag_on_target(&fenv, &site_admin_t, "outcomes_friendly_description").await?),
    );
    env.insert(
        "OUTCOME_AVERAGE_CALCULATION".into(),
        json!(flag_on_target(&fenv, &root_t, "outcome_average_calculation").await?),
    );
    env.insert(
        "MENU_OPTION_FOR_OUTCOME_DETAILS_PAGE".into(),
        json!(flag_on_target(&fenv, &site_admin_t, "menu_option_for_outcome_details_page").await?),
    );
    env.insert(
        "OUTCOMES_NEW_DECAYING_AVERAGE_CALCULATION".into(),
        json!(flag_on_target(&fenv, &root_t, "outcomes_new_decaying_average_calculation").await?),
    );
    env.insert(
        "ARCHIVE_OUTCOMES".into(),
        json!(flag_on_target(&fenv, &site_admin_t, "archive_outcomes").await?),
    );
    env.insert(
        "PREVENT_DELETION_OUTCOMES_WITH_OS_ALIGNMENTS".into(),
        json!(flag_on_target(&fenv, &site_admin_t, "prevent_deletion_outcomes_with_os_alignments").await?),
    );
    env.insert("LMGB_STUDENT_REPORTING".into(), json!(lmgb_student_reporting));

    let mastery_scales = flag_on_target(&fenv, &root_t, "account_level_mastery_scales").await?;
    let improved = flag_on_target(&fenv, &root_t, "improved_outcomes_management").await?;

    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;
    insert_mastery_scales_js_env(
        &mut env,
        &req,
        mastery_scales,
        "Course",
        course_id,
        ctx.course.account_id,
    )
    .await?;

    env.insert("IMPROVED_OUTCOMES_MANAGEMENT".into(), json!(improved));

    let (css_bundles, js_bundles, content) = outcomes_index_content(improved, mastery_scales);

    let page_spec = ctx.page(Page {
        title: Some("Learning Outcomes".into()),
        js_bundles,
        css_bundles,
        env,
        crumbs: vec![Crumb::link("Outcomes", format!("/courses/{course_id}/outcomes"))],
        active_tab: Some("outcomes"),
        context_in_env: true,
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}

async fn account_outcomes_page(req: Req, raw_account: String) -> Result<Response, Fallback> {
    let account_id: i64 = raw_account.parse().map_err(|_| Fallback("non-numeric id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, account_id, ACCOUNT_OUTCOMES_RIGHTS).await?;
    if !ctx.can("read") {
        return Err(Fallback("account outcomes#index unauthorized"));
    }
    let has_outcomes_tab = ctx.tabs().iter().any(|t| t.id == TabId::Builtin(nav::TAB_OUTCOMES));
    if !has_outcomes_tab && !ctx.can("manage_outcomes") {
        return Err(Fallback("account outcomes tab disabled"));
    }

    let pool = req.ctx.app.db.default_pool();
    let fenv = flag_env(&req, &shell);

    let root_acct_id = ctx.account.root_account_id.filter(|&r| r != 0).unwrap_or(account_id);
    let site_admin_t = load_account_target(&fenv, shell.site_admin).await?;
    let root_t = load_account_target(&fenv, root_acct_id).await?;

    // If account_level_mastery_scales is on and user can manage proficiency roles,
    // proficiency_roles_js_env embeds `role_json` arrays; hand off to Rails.
    let mastery_scales = flag_on_target(&fenv, &root_t, "account_level_mastery_scales").await?;
    if mastery_scales
        && (ctx.can("manage_proficiency_calculations") || ctx.can("manage_proficiency_scales"))
    {
        return Err(Fallback("account outcomes proficiency_roles_js_env"));
    }

    let root_group = ensure_root_outcome_group(
        &req,
        "Account",
        account_id,
        ctx.account.name.as_deref().unwrap_or("ROOT"),
        root_acct_id,
    )
    .await?;
    let global_root = match db::find_root_outcome_group(pool, None).await? {
        Some(g) => g,
        None => {
            writes::create_outcome_group(
                pool,
                None,
                None,
                None,
                "Global Outcomes",
                None,
                None,
                0,
                req.ctx.clock.now_naive(),
            )
            .await?
        }
    };

    let mut env = Map::new();
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: true,
            context: RceContext::Account {
                account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
            },
            account_chain: None,
        },
    )
    .await?;

    let root_group_json = outcome_group_json(&root_group, None, ctx.can("manage_outcomes"), false);
    let lmgb_student_reporting = flag_on(&fenv, ContextRef::Account(account_id), "lmgb_student_reporting").await?;

    env.insert("ROOT_OUTCOME_GROUP".into(), root_group_json);
    env.insert("CONTEXT_URL_ROOT".into(), Value::String(format!("/accounts/{account_id}")));
    env.insert(
        "ACCOUNT_CHAIN_URL".into(),
        Value::String(format!("/api/v1/accounts/{account_id}/account_chain")),
    );
    env.insert(
        "STATE_STANDARDS_URL".into(),
        Value::String("/api/v1/global/root_outcome_group".into()),
    );
    env.insert("GLOBAL_ROOT_OUTCOME_GROUP_ID".into(), json!(global_root.id));
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "manage_outcomes": ctx.can("manage_outcomes"),
            "manage_rubrics": ctx.can("manage_rubrics"),
            "can_manage_courses": ctx.can("manage_courses_admin"),
            "import_outcomes": ctx.can("import_outcomes"),
            "manage_proficiency_scales": ctx.can("manage_proficiency_scales"),
            "manage_proficiency_calculations": ctx.can("manage_proficiency_calculations"),
        }),
    );
    env.insert(
        "OUTCOMES_FRIENDLY_DESCRIPTION".into(),
        json!(flag_on_target(&fenv, &site_admin_t, "outcomes_friendly_description").await?),
    );
    env.insert(
        "OUTCOME_AVERAGE_CALCULATION".into(),
        json!(flag_on_target(&fenv, &root_t, "outcome_average_calculation").await?),
    );
    env.insert(
        "MENU_OPTION_FOR_OUTCOME_DETAILS_PAGE".into(),
        json!(flag_on_target(&fenv, &site_admin_t, "menu_option_for_outcome_details_page").await?),
    );
    env.insert(
        "OUTCOMES_NEW_DECAYING_AVERAGE_CALCULATION".into(),
        json!(flag_on_target(&fenv, &root_t, "outcomes_new_decaying_average_calculation").await?),
    );
    env.insert(
        "ARCHIVE_OUTCOMES".into(),
        json!(flag_on_target(&fenv, &site_admin_t, "archive_outcomes").await?),
    );
    env.insert(
        "PREVENT_DELETION_OUTCOMES_WITH_OS_ALIGNMENTS".into(),
        json!(flag_on_target(&fenv, &site_admin_t, "prevent_deletion_outcomes_with_os_alignments").await?),
    );
    env.insert("LMGB_STUDENT_REPORTING".into(), json!(lmgb_student_reporting));

    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, false, false).await?;
    if mastery_scales {
        insert_mastery_scales_js_env(&mut env, &req, true, "Account", account_id, account_id)
            .await?;
        env.insert("PROFICIENCY_CALCULATION_METHOD_ENABLED_ROLES".into(), json!([]));
        env.insert("PROFICIENCY_SCALES_ENABLED_ROLES".into(), json!([]));
    }

    let improved = flag_on_target(&fenv, &root_t, "improved_outcomes_management").await?;
    env.insert("IMPROVED_OUTCOMES_MANAGEMENT".into(), json!(improved));

    let (css_bundles, js_bundles, content) = outcomes_index_content(improved, mastery_scales);

    let page_spec = ctx.page(Page {
        title: Some("Learning Outcomes".into()),
        js_bundles,
        css_bundles,
        env,
        crumbs: vec![Crumb::link("Outcomes", format!("/accounts/{account_id}/outcomes"))],
        active_tab: Some("outcomes"),
        context_in_env: true,
        content,
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}

async fn course_rubrics_page(req: Req, raw_course: String, is_show: bool) -> Result<Response, Fallback> {
    let course_id: i64 = raw_course.parse().map_err(|_| Fallback("non-numeric id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, COURSE_OUTCOMES_RIGHTS).await?;
    if !ctx.can("manage_rubrics") && !ctx.can("read_rubrics") {
        return Err(Fallback("rubrics HTML unauthorized"));
    }
    let fenv = flag_env(&req, &shell);
    let enhanced = flag_on(&fenv, ContextRef::Course(course_id), "enhanced_rubrics").await?;
    if !enhanced {
        return Err(Fallback(if is_show {
            "legacy rubrics#show HTML view"
        } else {
            "legacy rubrics#index HTML view"
        }));
    }

    let pool = req.ctx.app.db.default_pool();
    let root_group = ensure_root_outcome_group(
        &req,
        "Course",
        course_id,
        ctx.course.name.as_deref().unwrap_or("ROOT"),
        ctx.course.root_account_id,
    )
    .await?;
    let root_group_json = outcome_group_json(&root_group, None, ctx.can("manage_outcomes"), false);

    let site_admin_t = load_account_target(&fenv, shell.site_admin).await?;
    let domain_root_t = load_account_target(&fenv, shell.root.id).await?;
    let ctx_root_t = load_account_target(&fenv, ctx.course.root_account_id).await?;
    let mastery_scales = flag_on_target(&fenv, &ctx_root_t, "account_level_mastery_scales").await?;

    let mut env = Map::new();
    env.insert("ROOT_OUTCOME_GROUP".into(), root_group_json);
    if is_show {
        env.insert(
            "PERMISSIONS".into(),
            json!({ "manage_rubrics": ctx.can("manage_rubrics") }),
        );
    } else {
        env.insert(
            "PERMISSIONS".into(),
            json!({
                "manage_outcomes": ctx.can("manage_outcomes"),
                "manage_rubrics": ctx.can("manage_rubrics"),
            }),
        );
        env.insert(
            "NON_SCORING_RUBRICS".into(),
            json!(flag_on_target(&fenv, &domain_root_t, "non_scoring_rubrics").await?),
        );
    }
    env.insert(
        "OUTCOMES_NEW_DECAYING_AVERAGE_CALCULATION".into(),
        json!(flag_on_target(&fenv, &domain_root_t, "outcomes_new_decaying_average_calculation").await?),
    );
    insert_mastery_scales_js_env(
        &mut env,
        &req,
        mastery_scales,
        "Course",
        course_id,
        ctx.course.account_id,
    )
    .await?;
    if !is_show {
        insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;
    }

    let course_crumb_name = ctx
        .course
        .course_code
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(ctx.course.name.as_deref().unwrap_or(""));
    let rubrics_url = format!("{}/courses/{course_id}/rubrics", req.base_url());
    env.insert(
        "breadcrumbs".into(),
        json!([
            { "name": course_crumb_name, "url": format!("/courses/{course_id}") },
            { "name": "Rubrics", "url": rubrics_url },
        ]),
    );
    env.insert("enhanced_rubrics_enabled".into(), json!(true));
    env.insert(
        "enhanced_rubric_assignments_enabled".into(),
        json!(flag_on_target(&fenv, &site_admin_t, "enhanced_rubrics_assignments").await?),
    );

    let page_spec = ctx.page(Page {
        css_bundles: vec!["enhanced_rubrics"],
        env,
        active_tab: Some("rubrics"),
        context_in_env: true,
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}

async fn account_rubrics_page(req: Req, raw_account: String) -> Result<Response, Fallback> {
    let account_id: i64 = raw_account.parse().map_err(|_| Fallback("non-numeric id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, account_id, ACCOUNT_OUTCOMES_RIGHTS).await?;
    if !ctx.can("manage_rubrics") && !ctx.can("read_rubrics") {
        return Err(Fallback("account rubrics HTML unauthorized"));
    }
    let fenv = flag_env(&req, &shell);
    let enhanced = flag_on(&fenv, ContextRef::Account(account_id), "enhanced_rubrics").await?;
    if !enhanced {
        return Err(Fallback("legacy rubrics#index HTML view"));
    }

    let pool = req.ctx.app.db.default_pool();
    let root_acct_id = ctx.account.root_account_id.filter(|&r| r != 0).unwrap_or(account_id);
    let root_group = ensure_root_outcome_group(
        &req,
        "Account",
        account_id,
        ctx.account.name.as_deref().unwrap_or("ROOT"),
        root_acct_id,
    )
    .await?;
    let root_group_json = outcome_group_json(&root_group, None, ctx.can("manage_outcomes"), false);

    let site_admin_t = load_account_target(&fenv, shell.site_admin).await?;
    let domain_root_t = load_account_target(&fenv, shell.root.id).await?;
    let ctx_root_t = load_account_target(&fenv, root_acct_id).await?;
    let mastery_scales = flag_on_target(&fenv, &ctx_root_t, "account_level_mastery_scales").await?;

    let mut env = Map::new();
    env.insert("ROOT_OUTCOME_GROUP".into(), root_group_json);
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "manage_outcomes": ctx.can("manage_outcomes"),
            "manage_rubrics": ctx.can("manage_rubrics"),
        }),
    );
    env.insert(
        "NON_SCORING_RUBRICS".into(),
        json!(flag_on_target(&fenv, &domain_root_t, "non_scoring_rubrics").await?),
    );
    env.insert(
        "OUTCOMES_NEW_DECAYING_AVERAGE_CALCULATION".into(),
        json!(flag_on_target(&fenv, &domain_root_t, "outcomes_new_decaying_average_calculation").await?),
    );
    insert_mastery_scales_js_env(&mut env, &req, mastery_scales, "Account", account_id, account_id)
        .await?;
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, false, false).await?;

    let rubrics_url = format!("{}/accounts/{account_id}/rubrics", req.base_url());
    env.insert(
        "breadcrumbs".into(),
        json!([
            { "name": ctx.account.name, "url": format!("/accounts/{account_id}") },
            { "name": "Rubrics", "url": rubrics_url },
        ]),
    );
    env.insert("enhanced_rubrics_enabled".into(), json!(true));
    env.insert(
        "enhanced_rubric_assignments_enabled".into(),
        json!(flag_on_target(&fenv, &site_admin_t, "enhanced_rubrics_assignments").await?),
    );

    let page_spec = ctx.page(Page {
        css_bundles: vec!["enhanced_rubrics"],
        env,
        active_tab: Some("rubrics"),
        context_in_env: true,
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}
