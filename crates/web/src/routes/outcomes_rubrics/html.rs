//! HTML page handlers for `outcomes-rubrics`:
//! - `GET /courses/{course_id}/outcomes` (`outcomes#index`)
//! - `GET /accounts/{account_id}/outcomes` (`outcomes#index`)
//! - `GET /courses/{course_id}/outcomes/{id}` (`outcomes#show`)
//! - `GET /courses/{course_id}/outcomes/users/{user_id}` (`outcomes#user_outcome_results`)
//! - `GET /courses/{course_id}/rubrics` (`rubrics#index`, `enhanced_rubrics` fast path)
//! - `GET /accounts/{account_id}/rubrics` (`rubrics#index`, `enhanced_rubrics` fast path)
//! - `GET /courses/{course_id}/rubrics/{id}` (`rubrics#show`, `enhanced_rubrics` fast path)

use std::collections::HashMap;
use std::fmt::Write as _;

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

pub async fn course_outcomes_show(
    State(app): State<AppState>,
    Path((course_id, outcome_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| course_outcome_show_page(req, course_id, outcome_id)).await
}

pub async fn course_user_outcome_results(
    State(app): State<AppState>,
    Path((course_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| {
        course_user_outcome_results_page(req, course_id, user_id)
    })
    .await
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
        let root_id = chain.last().copied().unwrap_or(account_id);
        let (_, ratings) = writes::find_or_create_default_outcome_proficiency(
            pool,
            "Account",
            root_id,
            root_id,
            req.ctx.clock.now_naive(),
        )
        .await?;
        prof_json = proficiency_as_json(&ratings);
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
        let root_id = chain.last().copied().unwrap_or(account_id);
        let cm = writes::find_or_create_default_outcome_calculation_method(
            pool,
            "Account",
            root_id,
            root_id,
            req.ctx.clock.now_naive(),
        )
        .await?;
        calc_json = calc_method_as_json(&cm);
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
        Value::String(format!("/api/v1/courses/{course_id}/outcome_groups/account_chain")),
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
        Value::String(format!("/api/v1/accounts/{account_id}/outcome_groups/account_chain")),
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
    let rubrics_url = format!("/courses/{course_id}/rubrics");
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

    let rubrics_url = format!("/accounts/{account_id}/rubrics");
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

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn format_ruby_float_html(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

fn render_outcome_result_li(
    course_id: i64,
    outcome_id: i64,
    result: Option<&db::LearningOutcomeResultRow>,
    show_results_link: bool,
) -> String {
    let (id_str, hidden_style) = match result {
        Some(r) => (r.id.to_string(), ""),
        None => ("blank".to_string(), "display: none;"),
    };
    let title_html = result
        .and_then(|r| r.title.as_deref())
        .map(escape_html)
        .unwrap_or_default();
    let score_html = result
        .and_then(|r| r.score)
        .map(format_ruby_float_html)
        .unwrap_or_else(|| "&nbsp;".to_string());
    let possible_html = result
        .and_then(|r| r.possible)
        .map(format_ruby_float_html)
        .unwrap_or_else(|| "&nbsp;".to_string());
    let mastery_html = if result.and_then(|r| r.mastery) == Some(true) {
        "\n      <span class=\"mastery\">(<i class=\"icon-check\" aria-hidden=\"true\"></i>mastered)</span>"
    } else {
        ""
    };
    let attempt_str = "1";
    let assessed_str = result
        .and_then(|r| r.assessed_at)
        .map(|dt| dt.format("%b %-d at %-I:%M%P").to_string())
        .unwrap_or_default();

    let mut out = String::new();
    let _ = writeln!(
        out,
        "<li class=\"outcome_result\" id=\"result_{id_str}\" style=\"{hidden_style}\">"
    );
    if show_results_link {
        let rid = result
            .map(|r| r.id.to_string())
            .unwrap_or_else(|| "{{ id }}".to_string());
        let _ = writeln!(
            out,
            "    <a href=\"/courses/{course_id}/outcomes/{outcome_id}/results/{rid}\" class=\"title\">\n    {title_html}\n    </a>"
        );
    } else {
        let _ = writeln!(
            out,
            "    <span class=\"title\">\n    {title_html}\n    </span>"
        );
    }
    let _ = writeln!(
        out,
        "  <div class=\"scoring\">\n    <span class=\"score\">{score_html}</span> out of <span class=\"possible\">{possible_html}</span>{mastery_html}\n  </div>\n  <div class=\"last_attempt\">\n    attempt #<span class=\"attempt\">{attempt_str}</span>, <span class=\"assessed_at_formatted\">{assessed_str}</span>\n  </div>"
    );
    if show_results_link {
        let uid = result
            .and_then(|r| r.user_id)
            .map(|u| u.to_string())
            .unwrap_or_else(|| "{{ user_id }}".to_string());
        let _ = writeln!(
            out,
            "    <div class=\"results_link\">\n      <a href=\"/courses/{course_id}/outcomes/users/{uid}\">all outcome results for this student</a>\n    </div>"
        );
    }
    out.push_str("</li>\n");
    out
}

fn render_outcome_alignment_li(
    course_id: i64,
    outcome_id: i64,
    alignment: Option<&writes::OutcomeAlignmentDetailRow>,
) -> String {
    match alignment {
        None => {
            let url = format!("/courses/{course_id}/outcomes/{outcome_id}/alignments/%7B%7B%20id%20%7D%7D");
            format!(
                "<li id=\"alignment_blank\" class=\"alignment\" data-url=\"{url}\" style=\"display: none;\">\n  <div class=\"header\">\n    <a class=\"title\" href=\"{url}\">&nbsp;</a>\n  </div>\n  <div class=\"links\"></div>\n  <div class=\"clear\"></div>\n</li>\n"
            )
        }
        Some(al) => {
            let ct = al.content_type.as_deref().unwrap_or("");
            let ct_lower = ct.to_ascii_lowercase();
            let ct_class = match ct {
                "Assignment" => match al.assignment_submission_types.as_deref() {
                    Some("online_quiz") => "quiz",
                    Some("discussion_topic") => "discussion_topic",
                    _ => "assignment",
                },
                "Quizzes::Quiz" => "quiz",
                "Rubric" => "rubric",
                "AssessmentQuestionBank" => "assessment_question_bank",
                _ => ct_lower.as_str(),
            };
            let prefix = al
                .context_code
                .as_deref()
                .and_then(|cc| cc.strip_prefix("course_"))
                .map(|id| format!("/courses/{id}"))
                .unwrap_or_else(|| format!("/courses/{course_id}"));
            let url = format!("{prefix}/outcomes/{outcome_id}/alignments/{}", al.id);
            let title = al
                .title
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(escape_html)
                .unwrap_or_else(|| "&nbsp;".to_string());
            let has_ra = if al.rubric_association_id.is_some() {
                " data-has-rubric-association=\"true\""
            } else {
                ""
            };
            let ct_class_html = escape_html(ct_class);
            let ct_lower_html = escape_html(&ct_lower);
            let url_html = escape_html(&url);
            format!(
                "<li id=\"alignment_{id}\" class=\"alignment {ct_class_html}\" data-id=\"{id}\"{has_ra} data-url=\"{url_html}\">\n  <div class=\"header\">\n    <a class=\"title icon-{ct_lower_html}\" href=\"{url_html}\">{title}</a>\n  </div>\n  <div class=\"links\"></div>\n  <div class=\"clear\"></div>\n</li>\n",
                id = al.id,
            )
        }
    }
}

async fn course_outcome_show_page(
    req: Req,
    raw_course: String,
    raw_outcome: String,
) -> Result<Response, Fallback> {
    let course_id: i64 = raw_course.parse().map_err(|_| Fallback("non-numeric id"))?;
    let outcome_id: i64 = raw_outcome.parse().map_err(|_| Fallback("non-numeric id"))?;
    if req.params.get("sort").is_some() || req.params.get("page").is_some() {
        return Err(Fallback("outcomes#show sort/page"));
    }
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, COURSE_OUTCOMES_RIGHTS).await?;
    if !ctx.can("manage_outcomes") {
        return Err(Fallback("outcomes#show unauthorized"));
    }
    let pool = req.ctx.app.db.default_pool();
    let Some(outcome) = writes::find_course_linked_outcome(pool, course_id, outcome_id).await? else {
        return Err(Fallback("outcomes#show not found"));
    };
    let alignments = writes::outcome_active_alignments_for_course(pool, outcome.id, course_id).await?;
    let results = writes::outcome_active_results_for_course(pool, outcome.id, course_id).await?;
    if results.len() > 10 {
        return Err(Fallback("outcomes#show pagination"));
    }

    let mut env = Map::new();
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
    env.insert(
        "PERMISSIONS".into(),
        json!({ "manage_outcomes": ctx.can("manage_outcomes") }),
    );

    let right_side = format!(
        "<a class=\"btn button-sidebar-wide\" href=\"/courses/{course_id}/outcomes\">\n    <i class=\"icon-arrow-left\"></i>\n    Back to Outcomes\n  </a>\n"
    );

    let mut content = String::new();
    content.push_str("<h2>Aligned Items</h2>\n");
    if alignments.is_empty() {
        content.push_str("No aligned items\n");
    }
    content.push_str("<ul id=\"alignments\" class=\"orderable\">\n");
    for al in &alignments {
        content.push_str(&render_outcome_alignment_li(course_id, outcome.id, Some(al)));
    }
    content.push_str("</ul>\n<h2 style=\"margin-top: 20px;\">Outcome Artifacts</h2>\n");
    if results.is_empty() {
        content.push_str("No artifacts\n");
    }
    content.push_str("<div id=\"outcome_results\">\n  <ul id=\"outcome_results_list\">\n");
    for r in &results {
        if let Some(at) = r.artifact_type.as_deref() {
            if !at.is_empty() && at != "Submission" {
                content.push_str(&render_outcome_result_li(course_id, outcome.id, Some(r), true));
            }
        }
    }
    content.push_str("  </ul>\n</div>\n<div style=\"display: none;\">\n  <div id=\"outcome_results_total_pages\">");
    let total_pages = if results.is_empty() { 0 } else { 1 };
    let _ = write!(content, "{total_pages}");
    let _ = writeln!(
        content,
        "</div>\n  <a href=\"/courses/{course_id}/outcomes/{}/results\" style=\"display: none;\" class=\"outcome_results_url\">&nbsp;</a>\n  <ul>",
        outcome.id
    );
    content.push_str(&render_outcome_result_li(course_id, outcome.id, None, true));
    content.push_str(&render_outcome_alignment_li(course_id, outcome.id, None));
    content.push_str("  </ul>\n</div>\n");

    let page_spec = ctx.page(Page {
        title: Some(outcome.short_description.clone()),
        js_bundles: vec!["outcome_alignment_v2"],
        css_bundles: vec!["learning_outcomes"],
        env,
        crumbs: vec![
            Crumb::link("Outcomes", format!("/courses/{course_id}/outcomes")),
            Crumb::link(
                outcome.short_description,
                format!("/courses/{course_id}/outcomes/{}", outcome.id),
            ),
        ],
        active_tab: Some("outcomes"),
        context_in_env: true,
        content,
        right_side: Some(right_side),
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}

const RUBRIC_CRITERION_DIALOG_HTML: &str = r#"<div id="rubric_long_description_dialog" style="display: none;">
  <div class="editing">
    <form id="edit_criterion_form" class="no-margin-bottom">
      <div>
        <label class="rating_form_label">Description
          <textarea class="description" rows="1" name="description"></textarea>
        </label>
        <i class="icon-warning icon-Solid description_error_message" aria-hidden="true" style="color: red; display: none">Please include a description</i>
      </div>
      <div>
        <label class="rating_form_label">Long Description
          <textarea class="long_description" rows="4" name="long_description"></textarea>
        </label>
      </div>
      <div class="button-container">
        <button type="button" class="btn btn button-secondary cancel_button">Cancel</button>
        <button type="button" class="btn save_button btn-primary">Update Criterion</button>
      </div>
    </form>
  </div>
  <div class="displaying"><div class="long_description"></div></div>
</div>
<div id="rubric_criterion_comments_dialog" style="display: none;">
  <div class="criterion_description" style="border-bottom: 1px solid #ccc; padding: 5px 0; font-size: 1.2em; font-weight: bold; margin-bottom: 5px;" tabindex="-1"></div>
  <div class="editing">
    <label for="criterion_comments_textarea">Additional Comments:</label>
    <textarea id="criterion_comments_textarea" class="criterion_comments" name="criterion_comments" style="width: 370px;"></textarea>
    <div class="button-container">
      <button type="button" class="btn btn button-secondary cancel_button">Cancel</button>
      <button type="button" class="btn save_button">Update Comments</button>
    </div>
  </div>
  <div class="displaying">Additional Comments:<div class="criterion_comments" style="margin-top: 10px;"></div></div>
</div>
<div id="rubric_rating_dialog" style="display: none;">
  <div class="description" style="border-bottom: 1px solid #ccc; padding: 5px 0; font-size: 1.2em; font-weight: bold; margin-bottom: 5px;">
    <span id="edit_rating_form_criterion_description"></span>
  </div>
  <div class="editing">
    <form id="edit_rating_form" class="no-margin-bottom">
      <div class="toggle_for_hide_points">
        <div><label id="rating_form_score_label" class="rating_form_label">Rating Score</label></div>
        <span id="rating_form_max_score_label" hidden>Rating max score</span>
        <input id="points" aria-labelledby="rating_form_score_label" type="text" size="2" name="points" class="no-margin-bottom span1" />
        <span class="range_rating">to &gt; <input aria-label="Rating min score" type="text" size="2" name="min_points" class="no-margin-bottom span1 min_points" placeholder="min"/></span>pts
      </div>
      <div>
        <label for="rating_form_title" class="rating_form_label">Rating Title</label>
        <input id="rating_form_title" type="text" class="rating_description" style="width: 90%;" name="description"/>
        <i class="icon-warning icon-Solid description_error_message" aria-hidden="true" style="color: red; display: none">Please include a rating title</i>
      </div>
      <div>
        <label for="rating_form_description" class="rating_form_label">Rating Description</label>
        <textarea id="rating_form_description" rows="4" style="width: 90%;" class="rating_long_description" name="rating_long_description" form="edit_rating_form"></textarea>
      </div>
      <div class="button-container">
        <button type="button" class="btn button-secondary cancel_button">Cancel</button>
        <button type="button" class="btn btn-primary save_button ok_button">Update Rating</button>
      </div>
    </form>
  </div>
</div>
"#;

async fn course_user_outcome_results_page(
    req: Req,
    raw_course: String,
    raw_user: String,
) -> Result<Response, Fallback> {
    let course_id: i64 = raw_course.parse().map_err(|_| Fallback("non-numeric id"))?;
    let user_id: i64 = raw_user.parse().map_err(|_| Fallback("non-numeric id"))?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, COURSE_OUTCOMES_RIGHTS).await?;
    if !ctx.can("manage") {
        return Err(Fallback("outcomes#user_outcome_results unauthorized"));
    }
    if ctx.can("read_as_admin") {
        // Admins may have account-chain links in right_side; hand off to Rails.
        return Err(Fallback("user_outcome_results admin account chain"));
    }

    let pool = req.ctx.app.db.default_pool();
    let Some((_, name_opt, _short_opt)) =
        writes::course_user_for_outcome_results(pool, course_id, user_id).await?
    else {
        return Err(Fallback("outcomes#user_outcome_results user not found"));
    };
    let user_name = name_opt.unwrap_or_default();
    let outcomes = writes::course_associated_outcomes(pool, course_id).await?;
    let outcome_ids: Vec<i64> = outcomes.iter().map(|o| o.id).collect();
    let results = writes::user_outcome_results_for_outcomes(pool, user_id, &outcome_ids).await?;

    let mut by_outcome: HashMap<i64, Vec<&db::LearningOutcomeResultRow>> = HashMap::new();
    for r in &results {
        if let Some(oid) = r.learning_outcome_id {
            by_outcome.entry(oid).or_default().push(r);
        }
    }

    let right_side = "<div class=\"rs-margin-bottom\">\n  </div>\n  <div class=\"show_all_artificts\">\n    <a href=\"#\" class=\"btn button-sidebar-wide\" id=\"show_all_artifacts_link\">Show All Artifacts</a>\n    <a href=\"#\" class=\"btn button-sidebar-wide\" id=\"hide_unassessed_outcomes_link\">Hide Unassessed Outcomes</a>\n  </div>\n".to_string();

    let mut content = String::new();
    content.push_str(
        "<style>\n#outcomes th { background-color: #444; color: #eee; padding: 5px 5px; font-size: 1.2em; text-align: center; }\n#outcomes th.outcome { text-align: left; }\n#outcomes td { padding: 2px 5px; text-align: center; border-bottom: 1px dotted #ccc; }\n#outcomes .short_description { text-align: left; min-width: 150px; }\n#outcomes .attempts .sub_attempt { font-size: 0.8em; }\n#outcomes .latest_score { white-space: nowrap; background-color: #fee; }\n#outcomes .out_of { font-size: 0.8em; }\n#outcomes .latest_score.mastery { background-color: #efe; }\n#outcomes td#outcome_results { text-align: left; }\n</style>\n",
    );
    let _ = writeln!(
        content,
        "<h1 class=\"screenreader-only\">Outcomes for {}</h1>\n<table id=\"outcomes\">\n<thead>\n  <tr>\n    <th class=\"outcome\">Outcome</th>\n    <th>Attempts</th>\n    <th>Latest Score</th>\n    <th>Avg Percent</th>\n</thead>\n<tbody>",
        escape_html(&user_name)
    );

    for o in &outcomes {
        let res_list = by_outcome.get(&o.id).map(Vec::as_slice).unwrap_or(&[]);
        let unassessed_cls = if res_list.is_empty() {
            "js_unassessed_outcome"
        } else {
            ""
        };
        let n_art = res_list.len();
        let attempts_word = if n_art == 1 {
            "1 attempt".to_string()
        } else {
            format!("{n_art} attempts")
        };
        let artifacts_word = if n_art == 1 {
            "1 artifact".to_string()
        } else {
            format!("{n_art} artifacts")
        };
        let latest = res_list.last().copied();
        let mastered = latest.and_then(|r| r.mastery) == Some(true);
        let mastery_cls = if mastered { "mastery" } else { "" };
        let mastery_title = if mastered {
            "Mastery on latest attempt"
        } else {
            "No Mastery on latest attempt"
        };
        let score_cell = match latest {
            None => " - ".to_string(),
            Some(r) => {
                let sc = r.score.map(format_ruby_float_html).unwrap_or_default();
                match r.possible {
                    Some(p) => format!("{sc}<span class=\"out_of\"> out of {}</span>", format_ruby_float_html(p)),
                    None => format!("{sc}<span class=\"out_of\"></span>"),
                }
            }
        };
        let percents: Vec<f64> = res_list.iter().filter_map(|r| r.percent).collect();
        let avg_cell = if percents.is_empty() {
            " - ".to_string()
        } else {
            let sum: f64 = percents.iter().sum();
            format!("{}%", sum * 100.0 / (res_list.len() as f64))
        };

        let _ = writeln!(
            content,
            "    <tr class=\" {unassessed_cls}\">\n      <td class=\"short_description\">{desc}</td>\n      <td class=\"attempts\">{attempts_word} <div class=\"sub_attempt\">from {artifacts_word}</div></td>\n      <td class=\"latest_score {mastery_cls}\" title=\"{mastery_title}\">{score_cell}</td>\n      <td class=\"avg_percent\">{avg_cell}</td>\n    </tr>",
            desc = escape_html(&o.short_description),
        );
        if !res_list.is_empty() {
            content.push_str(
                "      <tr class=\"artifact_details\" style=\"display: none;\">\n        <td colspan=\"4\" id=\"outcome_results\">\n          <ul id=\"outcome_results_list\">\n",
            );
            for r in res_list {
                content.push_str(&render_outcome_result_li(course_id, o.id, Some(r), false));
            }
            content.push_str("          </ul>\n        </td>\n      </tr>\n");
        }
    }
    content.push_str("  </tbody>\n</table>\n");
    content.push_str(RUBRIC_CRITERION_DIALOG_HTML);

    let page_spec = ctx.page(Page {
        title: Some(format!("Outcomes for {user_name}")),
        js_bundles: vec!["rubric_assessment", "user_outcome_results"],
        css_bundles: vec!["learning_outcomes"],
        crumbs: vec![Crumb::link("Outcomes", format!("/courses/{course_id}/outcomes"))],
        active_tab: Some("outcomes"),
        context_in_env: false,
        content,
        right_side: Some(right_side),
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}
