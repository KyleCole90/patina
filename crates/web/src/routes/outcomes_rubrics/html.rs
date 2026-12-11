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
use crate::page::nav;
use crate::page::rce::{RceContext, RceInputs, insert_rce_js_env};
use crate::page::{self, AccountShell, CourseShell, Crumb, Page, Req, Shell};

const COURSE_OUTCOMES_RIGHTS: &[&str] = &[
    "read",
    "manage",
    "read_as_admin",
    "use_student_view",
    "manage_files_add",
    "manage_files_edit",
    "manage_outcomes",
    "manage_rubrics",
    "read_rubrics",
    "manage_assignments_edit",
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
    "manage_assignments_edit",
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
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_outcomes_page(req, course_id, headers)).await
}

pub async fn account_outcomes_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| account_outcomes_page(req, account_id, headers)).await
}

pub async fn course_outcomes_show(
    State(app): State<AppState>,
    Path((course_id, outcome_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_outcome_show_page(req, course_id, outcome_id, headers)).await
}

pub async fn course_user_outcome_results(
    State(app): State<AppState>,
    Path((course_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        course_user_outcome_results_page(req, course_id, user_id, headers)
    })
    .await
}

pub async fn course_rubrics_index(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| course_rubrics_page(req, course_id, None)).await
}

pub async fn course_rubrics_show(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| course_rubrics_page(req, course_id, Some(id))).await
}

pub async fn account_rubrics_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| account_rubrics_page(req, account_id, None)).await
}

pub async fn account_rubrics_show(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| account_rubrics_page(req, account_id, Some(id))).await
}

pub async fn user_rubrics_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| user_rubrics_page(req, user_id, None, None)).await
}

pub async fn user_rubrics_show(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    page::serve(app, req, move |req| {
        user_rubrics_page(req, user_id, Some(id), Some(facts))
    })
    .await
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
        .map_err(crate::api::raised::db_err)
}

async fn flag_on_target(fenv: &FlagEnv<'_>, target: &Target, name: &str) -> Result<bool, Fallback> {
    fenv.feature_enabled(target, name)
        .await
        .map_err(crate::api::raised::db_err)
}

async fn flag_on(fenv: &FlagEnv<'_>, target_ref: ContextRef, name: &str) -> Result<bool, Fallback> {
    let Some(target) = Target::load(fenv, target_ref)
        .await
        .map_err(crate::api::raised::db_err)?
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
    // write-safety: find-or-create root outcome group; Rails' rerun finds it
    Ok(writes::create_outcome_group(
        pool,
        Some((context_type, context_id)),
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

pub(crate) async fn insert_mastery_scales_js_env(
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

fn outcomes_index_content(locale: &str, improved: bool, mastery_scales: bool) -> (Vec<&'static str>, Vec<&'static str>, String) {
    let mut css = vec!["tinymce"];
    let mut js = Vec::new();
    if improved {
        css.push("improved_outcomes_management");
    } else {
        css.push("learning_outcomes");
        js.push("learning_outcomes");
    }
    let h1 = crate::page::nav::esc(&crate::i18n::t(locale, "titles.learning_outcomes", "Learning Outcomes", &[]));
    let body = if improved || mastery_scales {
        css.push("proficiency_table");
        js.push("outcome_management");
        format!("<h1 class=\"screenreader-only\">{h1}</h1>\n\n\n\n    <div id=\"outcome_management\"></div>\n    <div id=\"outcomes\" style=\"display: none;\"></div>\n")
    } else {
        format!("<h1 class=\"screenreader-only\">{h1}</h1>\n\n\n\n  <div id=\"outcomes\"></div>\n")
    };
    (css, js, body)
}

/// `require_context`'s `api_find(Course.active, params[:course_id])`; its
/// `RecordNotFound` is the 404 page with no context.
pub(super) async fn course_param(req: &Req, raw: &str) -> Result<i64, Fallback> {
    crate::api::format::segment(raw)?;
    // `require_user` redirects to the login page before `require_context` looks the id up
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    crate::api::find::course_id_in(&req.ctx, raw).await?.ok_or(Fallback::NOT_FOUND)
}

/// `require_context`'s `api_find(User.active, params[:user_id])` (`self` is the
/// viewer); its `RecordNotFound` is the 404 page with no context. Every
/// caller's `:user_id` comes before another segment.
pub(super) async fn user_param(req: &Req, raw: &str) -> Result<i64, Fallback> {
    crate::api::format::segment(raw)?;
    // `require_user` redirects to the login page before `require_context` looks the id up
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let me = req.ctx.login.as_ref().map(|l| l.user.id);
    let pool = req.ctx.app.db.default_pool();
    crate::api::find::user_id(pool, req.ctx.domain_root_account.id, me, raw).await?.ok_or(Fallback::NOT_FOUND)
}

/// `rubrics#show` without enhanced rubrics: `params[:id].match?(Api::ID_REGEX)`, then
/// `find_by(rubric_id: params[:id])`. Any other id is the `RecordNotFound` (`not_found`).
fn legacy_rubric_id(raw: &str, at: crate::page::error_pages::ErrorAt) -> Result<i64, Fallback> {
    if !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Fallback::not_found_at(at));
    }
    crate::api::find::plain_id(raw)?.ok_or_else(|| Fallback::not_found_at(at))
}

async fn course_outcomes_page(mut req: Req, raw_course: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let course_id = course_param(&req, &raw_course).await?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, COURSE_OUTCOMES_RIGHTS).await?;
    let mut env = Map::new();
    // before_action :rce_js_env
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool: req.ctx.app.db.default_pool(),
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

    if !ctx.can("read") {
        let opts = crate::routes::discussions::pages::CourseUnauthOpts { env, active_tab: Some("outcomes"), ..Default::default() };
        return crate::routes::discussions::pages::render_course_unauthorized(&req, &shell, ctx, &headers, opts).await;
    }
    if !ctx.tab_enabled(nav::TAB_OUTCOMES) {
        return crate::routes::discussions::pages::redirect_course_tab_disabled(
            &req,
            &headers,
            &req.base_url(),
            course_id,
        );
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
    let ctx_root_account_id = ctx.course.root_account_id;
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

    let l = shell.locale.as_str();
    let (css_bundles, js_bundles, content) = outcomes_index_content(l, improved, mastery_scales);

    let student_view_button = (ctx.can("use_student_view") && !ctx.tab_hidden(nav::TAB_OUTCOMES))
        .then(|| format!("/courses/{course_id}/student_view/1"));
    let page_spec = ctx.page(Page {
        title: Some(crate::i18n::t(l, "titles.learning_outcomes", "Learning Outcomes", &[])),
        js_bundles,
        css_bundles,
        env,
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.outcomes", "Outcomes", &[]),
            format!("/courses/{course_id}/outcomes"),
        )],
        active_tab: Some("outcomes".into()),
        student_view_button,
        context_in_env: true,
        content,
        ..Page::default()
    });
    let res = page::render(&req, &shell, page_spec).await?;
    // `log_asset_access(["outcomes", @context], "outcomes", "other")`
    if !shell.anonymous {
    canvas_db::courses_rows::log_course_context_access(
        pool,
        shell.user.id,
        course_id,
        ctx_root_account_id,
        "outcomes",
        "other",
        req.ctx.clock.now_naive(),
    )
    .await
    .map_err(Fallback::after_write)?;
    }
    Ok(res)
}

async fn account_outcomes_page(mut req: Req, raw_account: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let account_id = page::account_id_param(&req, &raw_account).await?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, account_id, ACCOUNT_OUTCOMES_RIGHTS).await?;
    if !ctx.can("read") {
        // `before_action :rce_js_env` ran first
        let mut env = Map::new();
        insert_rce_js_env(
            &mut env,
            &RceInputs {
                pool: req.ctx.app.db.default_pool(),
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
        let gp = crate::routes::groups_collab::pages::render_unauthorized_in_account_env;
        return gp(&req, &shell, &headers, ctx, env, Some("outcomes")).await;
    }
    // `tab_enabled?(Account::TAB_OUTCOMES)`: `Account#tabs_available` lists the
    // tab for `manage_outcomes`, and never under the site admin root account
    let root_is_site_admin = ctx.account.root_account_id.filter(|&r| r != 0).unwrap_or(account_id) == shell.site_admin;
    if root_is_site_admin || !ctx.can("manage_outcomes") {
        // `render_tab_disabled`
        let msg = crate::i18n::t(&shell.locale, "application.notices.page_disabled_for_account", "That page has been disabled for this account", &[]);
        let res = crate::routes::modules::redirect_302(&format!("{}/accounts/{account_id}", req.base_url()), true)?;
        return Ok(crate::routes::auth::session_cookie::with_flash(&req.ctx, res, "notice", &msg));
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
            // write-safety: find-or-create root outcome group; Rails' rerun finds it
            writes::create_outcome_group(
                pool,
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

    let l = shell.locale.as_str();
    let (css_bundles, js_bundles, content) = outcomes_index_content(l, improved, mastery_scales);

    let page_spec = ctx.page(Page {
        title: Some(crate::i18n::t(l, "titles.learning_outcomes", "Learning Outcomes", &[])),
        js_bundles,
        css_bundles,
        env,
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.outcomes", "Outcomes", &[]),
            format!("/accounts/{account_id}/outcomes"),
        )],
        active_tab: Some("outcomes".into()),
        context_in_env: true,
        content,
        ..Page::default()
    });
    let res = page::render(&req, &shell, page_spec).await?;
    // `log_asset_access(["outcomes", @context], "outcomes", "other")`;
    // `@context_membership` is the user's own AccountUser on this account
    if !shell.anonymous {
        let me = shell.user.id;
        let direct = canvas_db::files_store::user_is_direct_account_user(pool, account_id, me)
            .await
            .map_err(Fallback::after_write)?;
        canvas_db::groups_collab_store::log_asset_access(
            pool,
            me,
            "Account",
            account_id,
            root_acct_id,
            &format!("outcomes:account_{account_id}"),
            "outcomes",
            "other",
            None,
            direct.then_some("AccountUser"),
            req.ctx.clock.now_naive(),
        )
        .await
        .map_err(Fallback::after_write)?;
    }
    Ok(res)
}

async fn course_rubrics_page(
    mut req: Req,
    raw_course: String,
    rubric_id_opt: Option<String>,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let rubric_id_opt = match rubric_id_opt {
        Some(r) => Some(crate::api::format::html_id(&r, "rubrics#show non-html format suffix")?.to_string()),
        None => None,
    };
    let course_id = course_param(&req, &raw_course).await?;
    let is_show = rubric_id_opt.is_some();
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, COURSE_OUTCOMES_RIGHTS).await?;
    if !ctx.can("manage_rubrics") && !ctx.can("read_rubrics") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course_id, Some("rubrics"))));
    }
    let fenv = flag_env(&req, &shell);
    let enhanced = flag_on(&fenv, ContextRef::Course(course_id), "enhanced_rubrics").await?;
    let rubric_id_num: Option<i64> = match (&rubric_id_opt, enhanced) {
        (Some(raw), false) => Some(legacy_rubric_id(
            raw,
            crate::page::error_pages::ErrorAt::new("Course", course_id, Some("rubrics")),
        )?),
        _ => None,
    };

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
    let non_scoring = flag_on_target(&fenv, &domain_root_t, "non_scoring_rubrics").await?;
    let range_rating = flag_on_target(&fenv, &domain_root_t, "rubric_criterion_range").await?;
    let instui_nav = flag_on_target(&fenv, &ctx_root_t, "instui_nav").await?;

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
        env.insert("NON_SCORING_RUBRICS".into(), json!(non_scoring));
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

    if !enhanced {
        if shell.locale != "en" {
            return Err(Fallback("legacy rubrics HTML in non-English locale"));
        }
        let legacy = build_legacy_rubrics_page(
            &req,
            pool,
            &shell,
            "Course",
            course_id,
            ctx.can("manage_rubrics"),
            ctx.can("manage_assignments_edit"),
            instui_nav,
            non_scoring,
            range_rating,
            rubric_id_num,
            env,
        )
        .await?;
        let page_spec = ctx.page(legacy);
        return page::render(&req, &shell, page_spec).await;
    }

    let course_crumb_name = ctx
        .course
        .course_code
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(ctx.course.name.as_deref().unwrap_or(""));
    let rubrics_url = format!("/courses/{course_id}/rubrics");
    let rubrics_label = crate::i18n::t_inferred(shell.locale.as_str(), "Rubrics", &[]);
    env.insert(
        "breadcrumbs".into(),
        json!([
            { "name": course_crumb_name, "url": format!("/courses/{course_id}") },
            { "name": rubrics_label, "url": rubrics_url },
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
        active_tab: Some("rubrics".into()),
        context_in_env: true,
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}

async fn account_rubrics_page(
    mut req: Req,
    raw_account: String,
    rubric_id_opt: Option<String>,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_account)?;
    let rubric_id_opt = match rubric_id_opt {
        Some(r) => Some(crate::api::format::html_id(&r, "rubrics#show non-html format suffix")?.to_string()),
        None => None,
    };
    // `require_user` redirects to the login page before `require_context` looks the id up
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let account_id = crate::api::find::account_id(&req.ctx, &raw_account).await?.ok_or(Fallback::NOT_FOUND)?;
    let is_show = rubric_id_opt.is_some();
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, account_id, ACCOUNT_OUTCOMES_RIGHTS).await?;
    if !ctx.can("manage_rubrics") && !ctx.can("read_rubrics") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Account", account_id, Some("rubrics"))));
    }
    let fenv = flag_env(&req, &shell);
    let enhanced = flag_on(&fenv, ContextRef::Account(account_id), "enhanced_rubrics").await?;
    let rubric_id_num: Option<i64> = match (&rubric_id_opt, enhanced) {
        (Some(raw), false) => Some(legacy_rubric_id(
            raw,
            crate::page::error_pages::ErrorAt::new("Account", account_id, Some("rubrics")),
        )?),
        _ => None,
    };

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
    let non_scoring = flag_on_target(&fenv, &domain_root_t, "non_scoring_rubrics").await?;
    let range_rating = flag_on_target(&fenv, &domain_root_t, "rubric_criterion_range").await?;
    let instui_nav = flag_on_target(&fenv, &ctx_root_t, "instui_nav").await?;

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
        env.insert("NON_SCORING_RUBRICS".into(), json!(non_scoring));
    }
    env.insert(
        "OUTCOMES_NEW_DECAYING_AVERAGE_CALCULATION".into(),
        json!(flag_on_target(&fenv, &domain_root_t, "outcomes_new_decaying_average_calculation").await?),
    );
    insert_mastery_scales_js_env(&mut env, &req, mastery_scales, "Account", account_id, account_id)
        .await?;
    if !is_show {
        insert_tutorial_js_env(&mut env, pool, &fenv, &shell, false, false).await?;
    }

    if !enhanced {
        if shell.locale != "en" {
            return Err(Fallback("legacy rubrics HTML in non-English locale"));
        }
        let legacy = build_legacy_rubrics_page(
            &req,
            pool,
            &shell,
            "Account",
            account_id,
            ctx.can("manage_rubrics"),
            ctx.can("manage_assignments_edit"),
            instui_nav,
            non_scoring,
            range_rating,
            rubric_id_num,
            env,
        )
        .await?;
        let page_spec = ctx.page(legacy);
        return page::render(&req, &shell, page_spec).await;
    }

    let rubrics_url = format!("/accounts/{account_id}/rubrics");
    let rubrics_label = crate::i18n::t_inferred(shell.locale.as_str(), "Rubrics", &[]);
    env.insert(
        "breadcrumbs".into(),
        json!([
            { "name": ctx.account.name, "url": format!("/accounts/{account_id}") },
            { "name": rubrics_label, "url": rubrics_url },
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
        active_tab: Some("rubrics".into()),
        context_in_env: true,
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}

async fn user_rubrics_page(
    req: Req,
    raw_user: String,
    rubric_id_opt: Option<String>,
    facts_opt: Option<crate::rescue::RequestFacts>,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_user)?;
    let rubric_id_opt = match rubric_id_opt {
        Some(r) => Some(crate::api::format::html_id(&r, "rubrics#show non-html format suffix")?.to_string()),
        None => None,
    };
    let is_show = rubric_id_opt.is_some();
    let target_uid = user_param(&req, &raw_user).await?;
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(_target_user) = canvas_db::outcomes_rubrics_writes::find_user_basic(pool, target_uid).await? else {
        // gone since `require_context` found it
        return Err(Fallback::NOT_FOUND);
    };
    // `User` `:manage` is granted to the user alone
    if target_uid != shell.user.id {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("User", target_uid, Some("rubrics"))));
    }

    let fenv = flag_env(&req, &shell);
    let domain_root_t = load_account_target(&fenv, shell.root.id).await?;
    let enhanced = flag_on_target(&fenv, &domain_root_t, "enhanced_rubrics").await?;
    let rubric_id_num: Option<i64> = match (&rubric_id_opt, enhanced) {
        (Some(raw), false) => Some(legacy_rubric_id(
            raw,
            crate::page::error_pages::ErrorAt::new("User", target_uid, Some("rubrics")),
        )?),
        _ => None,
    };

    let non_scoring = flag_on_target(&fenv, &domain_root_t, "non_scoring_rubrics").await?;
    let range_rating = flag_on_target(&fenv, &domain_root_t, "rubric_criterion_range").await?;
    let mastery_scales = flag_on_target(&fenv, &domain_root_t, "account_level_mastery_scales").await?;

    let mut env = Map::new();
    env.insert("ROOT_OUTCOME_GROUP".into(), Value::Null);
    if is_show {
        env.insert("PERMISSIONS".into(), json!({ "manage_rubrics": false }));
    } else {
        env.insert(
            "PERMISSIONS".into(),
            json!({ "manage_outcomes": false, "manage_rubrics": false }),
        );
        env.insert("NON_SCORING_RUBRICS".into(), json!(non_scoring));
    }
    env.insert(
        "OUTCOMES_NEW_DECAYING_AVERAGE_CALCULATION".into(),
        json!(flag_on_target(&fenv, &domain_root_t, "outcomes_new_decaying_average_calculation").await?),
    );
    if mastery_scales {
        insert_mastery_scales_js_env(&mut env, &req, true, "Account", shell.root.id, shell.root.id).await?;
    }

    let ctx_prefix = format!("/users/{target_uid}");
    if enhanced {
        env.insert(
            "breadcrumbs".into(),
            json!([{ "name": "Rubrics", "url": format!("{ctx_prefix}/rubrics") }]),
        );
        env.insert("enhanced_rubrics_enabled".into(), json!(true));
        env.insert(
            "enhanced_rubric_assignments_enabled".into(),
            json!(false),
        );
        let page_spec = Page {
            title: Some("Rubrics".into()),
            css_bundles: vec!["enhanced_rubrics"],
            env,
            active_tab: Some("rubrics".into()),
            crumbs: vec![Crumb::text("Rubrics")],
            ..Page::default()
        };
        return page::render(&req, &shell, page_spec).await;
    }

    let assets = page::assets::get().map_err(Fallback)?;
    let find_img = assets
        .url_for("images/find.png")
        .ok_or(Fallback("find.png asset"))?;
    let comment_img = assets
        .url_for("images/rubric_comment.png")
        .ok_or(Fallback("rubric_comment.png asset"))?;
    let me = shell.user.id;

    if let Some(rid) = rubric_id_num {
        let Some(_rubric) = db::find_bookmarked_rubric(pool, "User", target_uid, rid).await? else {
            return Err(Fallback("user rubrics#show not found"));
        };
        // `app/views/rubrics/show.html.erb:39` calls `@context.root_account.feature_enabled?(:instui_nav)`,
        // which raises `ActionView::Template::Error` (`NoMethodError: undefined method 'root_account' for an instance of User`).
        let facts = facts_opt.ok_or(Fallback("user rubrics#show missing facts"))?;
        let rid_str = rubric_id_opt.as_deref().unwrap_or("");
        let act = crate::rescue::Action {
            controller: "rubrics",
            action: "show",
            path_params: &[("user_id", &raw_user), ("id", rid_str)],
            format_json: false,
            context: Some(("User", target_uid)),
        };
        let raised = crate::rescue::Raised {
            class: "ActionView::Template::Error",
            message: "undefined method 'root_account' for an instance of User caused by undefined method 'root_account' for an instance of User",
        };
        return crate::rescue::server_error(&req, &shell, &facts, &act, &raised, Page::default()).await;
    }

    // `app/views/rubrics/user_index.html.erb`
    let raw_rubrics = db::list_bookmarked_rubrics(pool, "User", target_uid).await?;
    let mut seen = std::collections::HashSet::new();
    let mut rubrics: Vec<db::RubricRow> = Vec::with_capacity(raw_rubrics.len());
    for r in raw_rubrics {
        if seen.insert(r.id) {
                        rubrics.push(r);
        }
    }
    crate::routes::calendar::collate_by(
            &mut rubrics,
            |r| r.title.as_deref().unwrap_or(""),
            |a, b| a.title.cmp(&b.title).then_with(|| a.id.cmp(&b.id)),
            false,
            "rubrics#index ICU sort key",
        )?;

    let right_side = Some(format!(
        "<a href=\"{ctx_prefix}/rubrics\" class=\"btn button-sidebar-wide add_rubric_link\">\n\
           <i class=\"icon-add\"></i>\n\
           Add Rubric\n\
         </a>\n"
    ));
    let mut content = String::with_capacity(4096);
    let _ = write!(
        content,
        "<h1>User Rubrics</h1>\n\
         <a href=\"{ctx_prefix}/rubrics\" id=\"add_rubric_url\" style=\"display: none;\">&nbsp;</a>\n\
         <div id=\"rubrics\" class=\"raw_listing\">\n\
           <ul>\n"
    );
    for r in &rubrics {
        let r_title = r.title.as_deref().unwrap_or("");
        let r_title_esc = escape_html(r_title);
        let r_ctx_prefix = match (r.context_type.as_deref(), r.context_id) {
            (Some("Course"), Some(cid)) => format!("/courses/{cid}"),
            (Some("Account"), Some(aid)) => format!("/accounts/{aid}"),
            (Some("User"), Some(uid)) => format!("/users/{uid}"),
            _ => ctx_prefix.clone(),
        };
        let crit_len = match super::rubrics_api::decode_rubric_data(r.data.as_deref())? {
            Value::Array(arr) => arr.len(),
            _ => 0,
        };
        let crit_label = if crit_len == 1 {
            "1 criterion".to_string()
        } else {
            format!("{crit_len} criteria")
        };
        let pts = r.points_possible.unwrap_or(0.0);
        let pts_str = if (pts - pts.round()).abs() < f64::EPSILON {
            format!("{}", pts.round() as i64)
        } else {
            format!("{pts}")
        };
        let pts_label = if pts_str == "1" {
            "1 point possible".to_string()
        } else {
            format!("{pts_str} points possible")
        };
        let _ = write!(
            content,
            "    <li>\n\
                   <a href=\"{r_ctx_prefix}/rubrics/{}\" class=\"title\">{r_title_esc}</a>\n\
                   <span class=\"links\"></span>\n\
                   <span class=\"details\">\n\
                     {crit_label}<br/>\n\
                     {pts_label}\n\
                   </span>\n\
                 </li>\n",
            r.id
        );
    }
    let _ = write!(
        content,
        "  </ul>\n\
           <div style=\"display: none;\" id=\"rubric_parameters\">\n\
             <input type=\"hidden\" name=\"rubric_association[association_type]\" value=\"User\"/>\n\
             <input type=\"hidden\" name=\"rubric_association[association_id]\" value=\"{target_uid}\"/>\n\
             <input type=\"hidden\" name=\"rubric_association[purpose]\" value=\"bookmark\"/>\n\
           </div>\n\
           <span class=\"current_user_id\" style=\"display: none;\">{me}</span>\n\
           <a href=\"{ctx_prefix}/rubrics\" class=\"add_rubric_association_url\" style=\"display: none;\">&nbsp;</a>\n\
         </div>\n"
    );
    render_find_outcome_partial(&mut content, &format!("/accounts/{}", shell.root.id));
    render_legacy_rubric_partial(
        &mut content,
        &ctx_prefix,
        &shell.base_url,
        None,
        &[],
        false,
        false,
        false,
        false,
        non_scoring,
        range_rating,
        &[],
        &find_img,
        &comment_img,
    )?;
    content.push_str(RUBRIC_CRITERION_DIALOG_HTML);

    let page_spec = Page {
        title: Some("Rubrics".into()),
        js_bundles: vec!["edit_rubric"],
        css_bundles: vec!["learning_outcomes"],
        env,
        crumbs: vec![Crumb::text("Rubrics")],
        active_tab: Some("rubrics".into()),
        content,
        right_side,
        ..Page::default()
    };
    page::render(&req, &shell, page_spec).await
}

fn round_if_whole(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v}");
        s
    }
}

fn format_criterion_number(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v}")
    }
}

fn json_as_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
}

#[allow(clippy::too_many_arguments)]
/// `<%= value %>` for a rubric data scalar: strings as-is, numbers as Ruby prints them.
fn erb_scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) if n.is_i64() => Some(n.to_string()),
        _ => None,
    }
}

fn render_legacy_rubric_criterion(
    out: &mut String,
    criterion: Option<&Value>,
    rubric: Option<&db::RubricRow>,
    edit_view: bool,
    range_rating_enabled: bool,
    learning_outcome_ids: &[i64],
    comment_img: &str,
) -> Result<(), Fallback> {
    // ERB interpolates `criterion.id`, so a numeric id renders as its digits.
    let cid_owned = criterion.and_then(|c| c.get("id")).and_then(erb_scalar);
    let cid = cid_owned.as_deref();
    // `'ignore_criterion_for_scoring' if criterion.ignore_for_scoring`: Ruby truthiness.
    let ignore_for_scoring = criterion
        .and_then(|c| c.get("ignore_for_scoring"))
        .is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)));
    let learning_outcome_id = criterion
        .and_then(|c| c.get("learning_outcome_id"))
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
    let should_show_delete = if edit_view {
        if !learning_outcome_ids.is_empty() {
            learning_outcome_id.map_or(true, |id| !learning_outcome_ids.contains(&id))
        } else {
            true
        }
    } else {
        false
    };
    let range_rating_visible = range_rating_enabled && learning_outcome_id.is_none();
    let long_desc = criterion
        .and_then(|c| c.get("long_description"))
        .and_then(Value::as_str)
        .unwrap_or("");
    // `long_description_text = Sanitize.clean(long_description_text) if learning_outcome_criterion`
    let long_desc = if learning_outcome_id.is_some() {
        crate::user_content::sanitize_default(long_desc)?
    } else {
        long_desc.to_string()
    };
    let desc = criterion
        .and_then(|c| c.get("description"))
        .and_then(Value::as_str)
        .unwrap_or("Description of criterion");
    // `n((criterion.mastery_points rescue 5))`: 5 only without a criterion;
    // a criterion with no mastery_points renders `n(nil)`, which is blank.
    let mastery_pts = match criterion {
        None => Some(5.0),
        Some(c) => match c.get("mastery_points") {
            None | Some(Value::Null) => None,
            Some(v) => Some(json_as_f64(v).ok_or(Fallback("legacy rubric mastery_points"))?),
        },
    };
    let crit_pts = criterion
        .and_then(|c| c.get("points"))
        .and_then(json_as_f64)
        .unwrap_or(5.0);
    let use_range_flag = criterion
        .and_then(|c| c.get("criterion_use_range"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let free_form = rubric.and_then(|r| r.free_form_criterion_comments).unwrap_or(false);

    let tr_id = cid.unwrap_or("blank");
    let blank_cls = if criterion.is_none() { "blank" } else { "" };
    let ignore_cls = if ignore_for_scoring { "ignore_criterion_for_scoring" } else { "" };
    let lo_cls = if learning_outcome_id.is_some() { "learning_outcome_criterion" } else { "" };
    let tr_style = if criterion.is_none() { "display: none;" } else { "" };
    let lo_id_str = learning_outcome_id.map(|id| id.to_string()).unwrap_or_default();
    let cid_str = cid.unwrap_or("");
    let range_vis_cls = if range_rating_visible { "" } else { "hidden" };
    let range_checked = if use_range_flag && range_rating_enabled { "checked" } else { "" };

    let _ = write!(
        out,
        "<tr id=\"criterion_{}\" class=\"criterion {blank_cls} {ignore_cls} {lo_cls}\" style=\"{tr_style}\">\n\
           <td class=\"criterion_description hover-container pad-box-micro\"\n\
               aria-label=\"description of criterion\">\n\
             <div class=\"criterion_description_container\">\n\
               <div class=\"description_content\">\n\
                 <span class=\"outcome_sr_content\" aria-hidden=\"{}\">\n\
                   <i class=\"learning_outcome_flag icon-outcomes\" aria-hidden=\"true\"></i>\n\
                   <span class=\"screenreader-only\">This criterion is linked to a Learning Outcome</span>\n\
                 </span>\n\
                 <span role=\"text\">\n\
                   <span class=\"description description_title\">{}</span>\n\
                   <span class=\"learning_outcome_id\" style=\"display: none;\">{lo_id_str}</span>\n\
                   <span class=\"criterion_id\" style=\"display: none;\">{}</span>\n\
                   <div class=\"long_description small_description\">{long_desc}</div>\n\
                   <div role=\"text\" class=\"threshold toggle_for_hide_points \">\n\
                     threshold:\n\
                     <span class=\"mastery_points\">{}</span> pts\n\
                   </div>\n\
                 </span>\n\
                 <div class=\"hide_when_learning_outcome {range_vis_cls}\">\n\
                   <div class=\"criterion_use_range_div editing toggle_for_hide_points \">\n\
                     <label class=\"criterion_range_label\" aria-label=\"Range\">\n\
                       <input type=\"checkbox\" class=\"criterion_use_range\" {range_checked}/>\n\
                       <span aria-hidden=\"true\">Range</span>\n\
                     </label>\n\
                   </div>\n\
                 </div>\n\
               </div>\n\
               <div class=\"links editing\">\n",
        escape_html(tr_id),
        learning_outcome_id.is_none(),
        escape_html(desc),
        escape_html(cid_str),
        mastery_pts.map(format_criterion_number).unwrap_or_default(),
    );
    if learning_outcome_id.is_none() {
        out.push_str(
            "        <a href=\"#\" class=\"edit_criterion_link\" role=\"button\"><i class=\"icon-edit standalone-icon\"></i><span class=\"screenreader-only\">Edit criterion description</span></a>\n",
        );
    }
    if should_show_delete || rubric.is_none() {
        out.push_str(
            "        <a href=\"#\" class=\"delete_criterion_link\" role=\"button\"><i class=\"icon-trash standalone-icon\"></i><span class=\"screenreader-only\">Delete criterion row</span></a>\n",
        );
    }
    out.push_str("      </div>\n    </div>\n  </td>\n  <td style=\"padding: 0;\" aria-label=\"criterion ratings\">\n");

    let ratings_style = if free_form { "display: none;" } else { "" };
    let _ = writeln!(out, "    <div class=\"ratings\" style=\"{ratings_style}\">");

    let default_ratings = vec![
        json!({"id": "blank", "description": "Full Marks", "long_description": "", "points": 5.0}),
        json!({"id": "blank_2", "description": "No Marks", "long_description": "", "points": 0.0}),
    ];
    let ratings: &[Value] = criterion
        .and_then(|c| c.get("ratings"))
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .map(Vec::as_slice)
        .unwrap_or(&default_ratings);

    for (idx, rating) in ratings.iter().enumerate() {
        let last_rating = idx + 1 == ratings.len();
        let edge = idx == 0 || last_rating;
        let pts = rating.get("points").and_then(json_as_f64).unwrap_or(0.0);
        let next_pts = ratings
            .get(idx + 1)
            .and_then(|nr| nr.get("points"))
            .and_then(json_as_f64)
            .unwrap_or(0.0);
        let infinitesimal = (next_pts - pts).abs() < 1e-9;
        let use_range = use_range_flag && !infinitesimal && range_rating_enabled;
        let r_desc = rating.get("description").and_then(Value::as_str).unwrap_or("");
        let r_long = rating.get("long_description").and_then(Value::as_str).unwrap_or("");
        let r_id_owned = rating.get("id").and_then(erb_scalar).unwrap_or_default();
        let r_id = r_id_owned.as_str();
        let edge_cls = if edge { "edge_rating" } else { "" };
        let inf_cls = if infinitesimal { "infinitesimal" } else { "" };
        let range_style = if !use_range { "display: none;" } else { "" };
        let del_aria = if edge { "aria-hidden=true" } else { "" };
        let _ = write!(
            out,
            "      <div class=\"rating {edge_cls} {inf_cls} \">\n\
                     <div class=\"container\">\n\
                       <div class=\"rating-main\">\n\
                         <span role=\"text\" class=\"rating-content-wrapper\">\n\
                           <span class=\"nobr toggle_for_hide_points \">\n\
                             <span class=\"points\">{}</span>\n\
                             <span class=\"range_rating\" style=\"{range_style}\">to ><span class=\"min_points\">{}</span></span> pts\n\
                           </span>\n\
                           <span class=\"description rating_description_value\">{}</span>\n\
                           <span class=\"rating_long_description small_description\">{}</span>\n\
                         </span>\n\
                         <span class=\"rating_id\" style=\"display: none;\">{}</span>\n",
            round_if_whole(pts),
            format_criterion_number(next_pts),
            escape_html(r_desc),
            escape_html(r_long),
            escape_html(r_id),
        );
        if learning_outcome_id.is_none() {
            let _ = write!(
                out,
                "          <div class=\"editing links\">\n\
                             <a href=\"#\" class=\"edit_rating_link\" role=\"button\" aria-label=\"Edit rating\">\n\
                               <i class=\"icon-edit standalone-icon\" aria-hidden=\"true\"></i>\n\
                             </a>\n\
                             <a href=\"#\" class=\"delete_rating_link\" role=\"button\" aria-label=\"Delete rating\" {del_aria} >\n\
                               <i class=\"icon-trash standalone-icon\" aria-hidden=\"true\"></i>\n\
                             </a>\n\
                           </div>\n"
            );
        }
        out.push_str("        </div>\n");
        if learning_outcome_id.is_none() && !last_rating {
            out.push_str(
                "        <div class=\"editing links add_rating_link\">\n\
                   <a href=\"#\" class=\"add_rating_link_after\" aria-label=\"Add rating\" role=\"button\"><i class=\"icon-add icon-Solid\"></i></a>\n\
                 </div>\n",
            );
        }
        out.push_str("      </div>\n    </div>\n");
    }
    let custom_style = if free_form { "" } else { "display: none;" };
    let pts_rounded = round_if_whole(crit_pts);
    let _ = write!(
        out,
        "    </div>\n\
             <div style=\"{custom_style} font-size: 0.8em; margin: 5px;\" class=\"custom_ratings\">\n\
               This area will be used by the assessor to leave comments related to this criterion.\n\
             </div>\n\
           </td>\n\
           <td class=\"nobr points_form toggle_for_hide_points \" aria-label=\"criterion points\">\n\
             <div class=\"editing\" style=\"white-space: normal\">\n\
               <span style=\"white-space: nowrap; font-size: 0.8em\">\n\
                 <input type=\"text\" aria-label=\"Points\" value=\"{pts_rounded}\" class=\"criterion_points span1 no-margin-bottom\" /> pts\n\
               </span><br />\n\
             </div>\n\
             <div class=\"displaying\" role=\"text\">\n\
               <span style=\"white-space: nowrap;\">\n\
                 <span class=\"criterion_rating_points_holder\" style=\"display: none;\">\n\
                   <span class=\"criterion_rating_points\">&nbsp;</span> /\n\
                 </span>\n\
                 <span class=\"display_criterion_points\">{pts_rounded}</span> pts<br />\n\
               </span>\n\
             </div>\n\
             <div class=\"ignoring\">\n\
               <span> -- </span>\n\
             </div>\n\
             <div class=\"criterion_comments\">\n"
    );
    if !free_form {
        let _ = write!(
            out,
            "      <a href=\"#\" class=\"no-hover criterion_comments_link\" title=\"Additional Comments\">\n\
                     <img alt=\"Additional Comments\" src=\"{}\" />\n\
                   </a>\n\
                   <div class=\"custom_rating\" style=\"display: none;\"></div>\n",
            escape_html(comment_img),
        );
    }
    out.push_str("    </div>\n  </td>\n</tr>\n");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_legacy_rubric_partial(
    out: &mut String,
    ctx_prefix: &str,
    base_url: &str,
    rubric: Option<&db::RubricRow>,
    criteria: &[Value],
    editable: bool,
    edit_view: bool,
    for_context: bool,
    can_update_rubric: bool,
    non_scoring_rubrics: bool,
    range_rating_enabled: bool,
    learning_outcome_ids: &[i64],
    find_img: &str,
    comment_img: &str,
) -> Result<(), Fallback> {
    let div_id = rubric
        .map(|r| format!("rubric_{}", r.id))
        .unwrap_or_else(|| "default_rubric".to_string());
    let div_style = if rubric.is_some() { "" } else { "display: none;" };
    let title_input = rubric
        .and_then(|r| r.title.as_deref())
        .unwrap_or("Some Rubric");
    let title_disp = rubric.and_then(|r| r.title.as_deref()).unwrap_or("Title");
    let search_url = format!("{base_url}/search/rubrics?q=");
    let find_link_style = if rubric.is_some() { "display: none;" } else { "" };
    let links_style = if editable && edit_view { "" } else { "display: none;" };
    let rubric_id_tpl = rubric
        .map(|r| r.id.to_string())
        .unwrap_or_else(|| "%7B%7B%20id%20%7D%7D".to_string());
    let copy_edit_cls = if rubric.is_some() && !can_update_rubric { "copy_edit" } else { "" };
    let delete_href = if for_context {
        format!("{ctx_prefix}/rubrics/{rubric_id_tpl}")
    } else {
        format!("{ctx_prefix}/rubric_associations/%7B%7B%20rubric_association_id%20%7D%7D")
    };
    let delete_url_href = if for_context {
        format!("{ctx_prefix}/rubrics/{rubric_id_tpl}")
    } else {
        format!("{ctx_prefix}/rubric_associations/%7B%7B%20association_id%20%7D%7D")
    };
    let free_form = rubric.and_then(|r| r.free_form_criterion_comments).unwrap_or(false);
    let hide_score = rubric.and_then(|r| r.hide_score_total).unwrap_or(false);
    let locked_span_style = if editable { "display: none;" } else { "" };
    let total_pts = round_if_whole(rubric.and_then(|r| r.points_possible).unwrap_or(5.0));

    let _ = write!(
        out,
        "<div class=\"rubric_container rubric  \" id=\"{div_id}\" style=\"{div_style}\">\n\
           <div class=\"screenreader-only rubric-screenreader-title\">\n\
             <h2>Rubric</h2>\n\
           </div>\n\
           <div class=\"rubric_title\">\n\
             <div class=\"editing\" style=\"text-align: left\">\n\
               <label class=\"rubric-title-label\">\n\
                 Title:\n\
                 <input id=\"rubric-title\" type=\"text\" class=\"no-margin-bottom\" name=\"title\"\n\
                       value=\"{}\" style=\"width: 200px;\" maxlength=\"255\" />\n\
               </label>\n\
               <a href=\"{search_url}\" style=\"display: none;\" aria-hidden=\"true\">\n\
                 <img alt=\"\" src=\"{}\" /> Find Rubric\n\
               </a>\n\
               <div class=\"editing\">\n\
                 <i class=\"icon-warning icon-Solid title_error_message\"\n\
                   aria-hidden=\"true\"\n\
                   style=\"color: #AE1B1F; padding: 5px 0 5px 35px; vertical-align: middle; font-weight: normal;\n\
                           display: none; align-items: center; gap: 5px; font-size: 14px;\">\n\
                   Please include a title\n\
                 </i>\n\
               </div>\n\
             </div>\n\
             <div class=\"editing\">\n\
               <a href=\"{search_url}\" class=\"find_rubric_link icon-search\" role=\"button\"\n\
                  style=\"{find_link_style}\" title=\"Find Existing Rubric\">Find a Rubric</a>\n\
             </div>\n\
             <div class=\"displaying\">\n\
               <span class=\"title\" tabindex=\"-1\">{}</span>\n\
             </div>\n\
             <div class=\"has-assessments-warning\" style=\"display: none;\">\n\
               You&#39;ve already rated students with this rubric.  Any major changes could affect their assessment results.\n\
             </div>\n\
             <div style=\"{links_style}\" class=\"links displaying pull-right\">\n\
               <a href=\"{ctx_prefix}/rubrics/{rubric_id_tpl}\"\n\
                  class=\"{copy_edit_cls} edit_rubric_link no-print no-hover\"\n\
                  style=\"{find_link_style}\" title=\"Edit Rubric\" aria-label=\"Edit Rubric\" role=\"button\"><i class=\"icon-edit standalone-icon\"></i></a>\n\
               <a href=\"{search_url}\" class=\"find_rubric_link no-print no-hover\"\n\
                  style=\"{find_link_style}\" title=\"Find Another Rubric\" aria-label=\"Find Another Rubric\" role=\"button\"><i class=\"icon-search standalone-icon\"></i></a>\n\
               <a href=\"{delete_href}\" class=\"delete_rubric_link no-print no-hover\"\n\
                  style=\"{find_link_style}\" title=\"Delete Rubric\" aria-label=\"Delete Rubric\" role=\"button\"><i class=\"icon-trash standalone-icon\"></i></a>\n\
               <div style=\"display: none;\">\n\
                 <div class=\"use_for_grading\">&nbsp;</div>\n\
                 <div class=\"free_form_criterion_comments\">{}</div>\n\
                 <div class=\"hide_score_total\">{}</div>\n\
                 <div class=\"hide_outcome_results\">&nbsp;</div>\n\
                 <div class=\"hide_points\">&nbsp;</div>\n\
                 <div class=\"rubric_association_id\">&nbsp;</div>\n\
                 <div class=\"user_id\">&nbsp;</div>\n\
                 <div class=\"assessment_type\"></div>\n\
                 <a href=\"{ctx_prefix}/rubric_associations/%7B%7B%20rubric_association_id%20%7D%7D/assessments/%7B%7B%20assessment_id%20%7D%7D\" rel=\"nofollow\" class=\"edit_assessment_link\">&nbsp;</a>\n\
                 <a href=\"{ctx_prefix}/rubrics/%7B%7B%20rubric_id%20%7D%7D\" class=\"edit_rubric_url\">&nbsp;</a>\n\
                 <a href=\"{delete_url_href}\" class=\"delete_rubric_url\">&nbsp;</a>\n\
               </div>\n\
             </div>\n\
             <div style=\"font-size: 0.8em; display: none\"class=\"links displaying locked\">\n\
               <span style=\"{locked_span_style}\">Can&#39;t change a rubric once you&#39;ve started using it.</span>\n\
               <a href=\"{delete_url_href}\" class=\"delete_rubric_url\" style=\"display: none;\">&nbsp;</a>\n\
             </div>\n\
           </div>\n\
           <table class=\"rubric_table\">\n\
             <caption><div class=\"screenreader-only\"><span class=\"title\">{}</span></div></caption>\n\
             <thead>\n\
               <tr>\n\
                 <th scope=\"col\">Criteria</th>\n\
                 <th scope=\"col\">Ratings</th>\n\
                 <th scope=\"col\" class=\"toggle_for_hide_points \">Pts</th>\n\
               </tr>\n\
             </thead>\n\
             <tbody>\n",
        escape_html(title_input),
        escape_html(find_img),
        escape_html(title_disp),
        if free_form { "true" } else { "&nbsp;" },
        if hide_score { "true" } else { "&nbsp;" },
        escape_html(title_disp),
    );
    if rubric.is_some() {
        for c in criteria {
            render_legacy_rubric_criterion(
                out,
                Some(c),
                rubric,
                edit_view,
                range_rating_enabled,
                learning_outcome_ids,
                comment_img,
            )?;
        }
    }
    render_legacy_rubric_criterion(
        out,
        None,
        None,
        false,
        range_rating_enabled,
        &[],
        comment_img,
    )?;

    let free_form_checked = if free_form { "checked" } else { "" };
    let _ = write!(
        out,
        "    </tbody>\n\
           </table>\n\
           <div class=\"rubric-footer\" aria-label=\"Rubric criteria configuration\">\n\
             <div class=\"editing pull-left\">\n\
               <span id=\"add_criterion_holder\" class=\"criterion_link\"></span>\n\
             </div>\n\
             <div class=\"total_points_holder toggle_for_hide_points \" style=\"\">\n\
               <span role=\"text\">Total Points:\n\
                 <span class=\"rubric_total\">{total_pts}</span> <span class=\"assessing\">out of {total_pts}</span>\n\
               </span>\n\
             </div>\n\
           </div>\n\
         </div>\n\
         <div id=\"edit_rubric\" style=\"display: none;\">\n\
           <form id=\"edit_rubric_form\" class=\"edit-rubric-form no-margin-bottom\" aria-label=\"Rubric configuration\">\n\
             <div class=\"rubric_custom_ratings\" style=\"display: none;\">\n\
               <label>\n\
                 <input type=\"checkbox\" id=\"rubric_custom_rating\" class=\"rubric_custom_rating\" {free_form_checked}/>\n\
                 I&#39;ll write free-form comments when assessing students\n\
               </label>\n\
             </div>\n"
    );
    if non_scoring_rubrics {
        out.push_str(
            "    <div class=\"hide_points\" style=\"display: none;\">\n\
                   <label>\n\
                     <input type=\"checkbox\" id=\"hide_points\" name=\"hide_points\" class=\"hide_points_checkbox\" />\n\
                     Remove points from rubric\n\
                   </label>\n\
                 </div>\n\
                 <div class=\"hide_outcome_results\" style=\"display: none;\">\n\
                   <label>\n\
                     <input type=\"checkbox\" id=\"hide_outcome_results\" class=\"hide_outcome_results_checkbox\" />\n\
                     Don&#39;t post Outcomes results to Learning Mastery Gradebook\n\
                   </label>\n\
                 </div>\n",
        );
    }
    out.push_str(
        "    <div class=\"rubric_grading\" style=\"display: none;\">\n\
               <label>\n\
                 <input type=\"checkbox\" id=\"grading_rubric\" class=\"grading_rubric_checkbox\" />\n\
                 Use this rubric for assignment grading\n\
               </label>\n\
             </div>\n\
             <div class=\"totalling_rubric\" style=\"display: none;\">\n\
               <label>\n\
                 <input type=\"checkbox\" id=\"totalling_rubric\" class=\"totalling_rubric_checkbox\" />\n\
                 Hide score total for assessment results\n\
               </label>\n\
             </div>\n\
             <div class=\"ic-Action-header ic-Action-header--half-margin\">\n\
               <div class=\"ic-Action-header__Primary\">\n\
                 <button type=\"button\" class=\"Button cancel_button\">Cancel</button>\n\
                 <button type=\"submit\" class=\"Button Button--primary save_button\">Create Rubric</button>\n\
               </div>\n\
             </div>\n\
           </form>\n\
         </div>\n",
    );
    Ok(())
}

fn render_find_outcome_partial(out: &mut String, ctx_prefix: &str) {
    let _ = write!(
        out,
        "<div id=\"find_outcome_criterion_dialog\" style=\"display: none;\" class=\"find_outcome\">\n\
           <div class=\"loading_message\" style=\"margin: 10px; text-align: center;\"></div>\n\
           <table style=\"border-collapse: collapse;\" class=\"outcomes_holder side_tabs_table\" style=\"display: none;\">\n\
             <tr>\n\
               <td class=\"left\">\n\
                 <ul class=\"outcomes_selects unstyled_list side_tabs\" style=\"max-height: 350px; width: 200px;\">\n\
                   <li class=\"outcomes_select blank\" style=\"display: none;\">\n\
                     <a href=\"#\">\n\
                       <span class=\"title\">&nbsp;</span>\n\
                       <span class=\"id\" style=\"display: none;\">&nbsp;</span>\n\
                     </a>\n\
                     <div class=\"display_name\" style=\"font-size: 0.8em;\">&nbsp;</div>\n\
                   </li>\n\
                 </ul>\n\
               </td>\n\
               <td class=\"right\">\n\
                 <div class=\"side_tabs_content outcomes_list\" style=\"max-height: 350px;\">\n\
                   <div class=\"outcome blank\" style=\"display: none; cursor: pointer;\" title=\"Select and Add Criterion\">\n\
                     <div class=\"learning_outcome_id\" style=\"display: none;\"></div>\n\
                     <div class=\"header short_description\" style=\"font-weight: bold; font-size: 1.2em;\"></div>\n\
                     <div class=\"body description\" style=\"margin: 10px 0; font-size: 0.8em;\"></div>\n\
                     <div>Criterion Ratings:</div>\n\
                     <table>\n\
                       <tr>\n\
                         <td class=\"rating blank\" style=\"display: none; padding: 2px 5px;\">\n\
                           <div class=\"description\"></div>\n\
                           <div class=\"long_description\" style=\"font-size: 0.8em;\"></div>\n\
                           <div><span class=\"points\"></span> pts</div>\n\
                         </td>\n\
                       </tr>\n\
                     </table>\n\
                     <div style=\"font-size: 0.8em; margin-bottom: 10px;\">\n\
                       threshold: <span class=\"mastery_points\">&nbsp;</span> pts\n\
                     </div>\n\
                     <div class=\"button-container\">\n\
                       <button type=\"button\" class=\"btn select_outcome_link\" style=\"float: right; margin: 0 0.5em 0.5em 0.5em;\">Add Outcome</button>\n\
                       <div style=\"float: right; margin-top: 0.5em;\">\n\
                         <input type=\"checkbox\" class=\"criterion_for_scoring\" checked /><label>use this criterion for scoring</label>\n\
                       </div>\n\
                     </div>\n\
                   </div>\n\
                 </div>\n\
               </td>\n\
             </tr>\n\
           </table>\n\
           <a href=\"{ctx_prefix}/outcomes/list\" style=\"display: none;\" class=\"outcomes_list_url\">&nbsp;</a>\n\
         </div>\n"
    );
}

#[allow(clippy::too_many_arguments)]
async fn build_legacy_rubrics_page(
    req: &Req,
    pool: &canvas_db::PgPool,
    shell: &Shell,
    ctx_type: &str,
    ctx_id: i64,
    can_manage_rubrics: bool,
    can_manage_assignments_edit: bool,
    instui_nav: bool,
    non_scoring_rubrics: bool,
    range_rating_enabled: bool,
    rubric_id_opt: Option<i64>,
    env: Map<String, Value>,
) -> Result<Page, Fallback> {
    let assets = page::assets::get().map_err(Fallback)?;
    let find_img = assets
        .url_for("images/find.png")
        .ok_or(Fallback("find.png asset"))?;
    let comment_img = assets
        .url_for("images/rubric_comment.png")
        .ok_or(Fallback("rubric_comment.png asset"))?;
    let ctx_prefix = if ctx_type == "Course" {
        format!("/courses/{ctx_id}")
    } else {
        format!("/accounts/{ctx_id}")
    };
    let me = shell.user.id;
    let can_rubric_ctx_edit = can_manage_rubrics || can_manage_assignments_edit;

    if let Some(rid) = rubric_id_opt {
        let Some(rubric) = db::find_bookmarked_rubric(pool, ctx_type, ctx_id, rid).await? else {
            return Err(Fallback("legacy rubrics#show not found"));
        };
        if rubric.context_type.as_deref() != Some(ctx_type) || rubric.context_id != Some(ctx_id) {
            return Err(Fallback("legacy rubrics#show cross-context rubric"));
        }
        let grading_counts: HashMap<i64, i64> =
            db::rubric_for_grading_association_counts(pool, &[rubric.id])
                .await?
                .into_iter()
                .collect();
        let grading_cnt = grading_counts.get(&rubric.id).copied().unwrap_or(0);
        let can_update =
            !rubric.read_only.unwrap_or(false) && grading_cnt < 2 && can_rubric_ctx_edit;
        let can_delete = can_rubric_ctx_edit;
        let lo_ids = db::rubric_learning_outcome_ids_from_results(pool, rubric.id).await?;
        let criteria = match super::rubrics_api::decode_rubric_data(rubric.data.as_deref())? {
            Value::Array(arr) => arr,
            _ => vec![],
        };
        let r_title = rubric.title.clone().unwrap_or_default();
        let r_title_esc = escape_html(&r_title);

        let mut content = String::with_capacity(8192);
        content.push_str(
            "<style>\n\
               #rubrics .find_rubric_link { display: none; }\n\
               #rubrics .rubric_title .links { display: none; }\n\
               #right-side-wrapper { height: 100%; }\n\
             </style>\n",
        );
        let mut right_side: Option<String> = None;
        let mut action_btns = String::new();
        if can_manage_rubrics {
            if can_update {
                // only the instui_nav header gives the icons a margin
                let icon_style = if instui_nav { " style=\"margin-right: 7px;\"" } else { "" };
                let _ = writeln!(
                    action_btns,
                    "<a href=\"#\" class=\"edit_rubric_link Button button-sidebar-wide\"><i class=\"icon-edit\" aria-hidden=\"true\"{icon_style}></i> Edit Rubric</a>"
                );
            } else {
                action_btns.push_str(
                    "Rubrics cannot be modified once they have been used in more than one place.\n",
                );
            }
            if can_delete {
                let del_style = if instui_nav { " style=\"margin-left: 12px\"" } else { "" };
                let icon_style = if instui_nav { " style=\"margin-right: 7px;\"" } else { "" };
                let _ = writeln!(
                    action_btns,
                    "<a href=\"#\"{del_style} class=\"delete_rubric_link Button button-sidebar-wide\"><i class=\"icon-trash\" aria-hidden=\"true\"{icon_style}></i> Delete Rubric</a>"
                );
            }
        }
        let _ = writeln!(
            action_btns,
            "<a href=\"{ctx_prefix}/rubrics\" class=\"rubrics_url\" style=\"display: none;\">&nbsp;</a>"
        );
        if instui_nav {
            let _ = write!(
                content,
                "<div class=\"rubric-header\">\n\
                   <div class=\"rubric-header-left\">\n\
                     <h1 class=\"rubric-title\">{r_title_esc}</h1>\n\
                   </div>\n\
                   <div class=\"rubric-header-right\" id=\"rubric-action-buttons\">\n\
                     {action_btns}\n\
                   </div>\n\
                 </div>\n"
            );
        } else {
            right_side = Some(format!(
                "<div id=\"rubric-action-buttons\">\n{action_btns}</div>\n"
            ));
        }

        content.push_str("<div id=\"rubrics\" class=\"raw_listing\">\n");
        render_legacy_rubric_partial(
            &mut content,
            &ctx_prefix,
            &shell.base_url,
            Some(&rubric),
            &criteria,
            can_update,
            true,
            true,
            can_update,
            non_scoring_rubrics,
            range_rating_enabled,
            &lo_ids,
            &find_img,
            &comment_img,
        )?;
        let _ = write!(
            content,
            "  <div style=\"display: none;\" id=\"rubric_parameters\">\n\
                 <input type=\"hidden\" name=\"rubric_association[association_type]\" value=\"{ctx_type}\"/>\n\
                 <input type=\"hidden\" name=\"rubric_association[association_id]\" value=\"{ctx_id}\"/>\n\
                 <input type=\"hidden\" name=\"rubric_association[purpose]\" value=\"bookmark\"/>\n\
               </div>\n\
               <span class=\"current_user_id\" style=\"display: none;\">{me}</span>\n\
               <a href=\"{ctx_prefix}/rubrics\" class=\"add_rubric_association_url\" style=\"display: none;\">&nbsp;</a>\n\
             </div>\n"
        );
        render_find_outcome_partial(&mut content, &ctx_prefix);
        render_legacy_rubric_partial(
            &mut content,
            &ctx_prefix,
            &shell.base_url,
            None,
            &[],
            false,
            false,
            false,
            false,
            non_scoring_rubrics,
            range_rating_enabled,
            &[],
            &find_img,
            &comment_img,
        )?;
        content.push_str(RUBRIC_CRITERION_DIALOG_HTML);

        Ok(Page {
            title: Some(r_title.clone()),
            js_bundles: vec!["edit_rubric", "rubrics_show"],
            css_bundles: vec!["learning_outcomes", "side_tabs_table"],
            env,
            crumbs: vec![
                Crumb::link("Rubrics", format!("{ctx_prefix}/rubrics")),
                Crumb::text(r_title),
            ],
            active_tab: Some("rubrics".into()),
            context_in_env: true,
            content,
            right_side,
            ..Page::default()
        })
    } else {
        let raw_rubrics = db::list_bookmarked_rubrics(pool, ctx_type, ctx_id).await?;
        let mut seen = std::collections::HashSet::new();
        let mut rubrics: Vec<db::RubricRow> = Vec::with_capacity(raw_rubrics.len());
        for r in raw_rubrics {
            if seen.insert(r.id) {
                if (r.context_type.as_deref() != Some(ctx_type) || r.context_id != Some(ctx_id))
                    && r.context_type.as_deref() != Some("Account")
                {
                    return Err(Fallback("legacy rubrics#index cross-context rubric"));
                }
                                rubrics.push(r);
            }
        }
        crate::routes::calendar::collate_by(
            &mut rubrics,
            |r| r.title.as_deref().unwrap_or(""),
            |a, b| a.title.cmp(&b.title).then_with(|| a.id.cmp(&b.id)),
            false,
            "rubrics#index ICU sort key",
        )?;

        let rids: Vec<i64> = rubrics.iter().map(|r| r.id).collect();
        let grading_counts: HashMap<i64, i64> =
            db::rubric_for_grading_association_counts(pool, &rids)
                .await?
                .into_iter()
                .collect();

        let mut content = String::with_capacity(8192);
        content.push_str(
            "<style>\n\
               #rubrics .find_rubric_link { display: none; }\n\
               #right-side-wrapper { height: 100%; }\n\
             </style>\n",
        );
        let mut right_side: Option<String> = None;
        if instui_nav {
            content.push_str(
                "<div class=\"rubric-header\">\n\
                   <div class=\"rubric-header-left\">\n\
                     <h1 class=\"rubric-title\">Rubrics</h1>\n\
                   </div>\n",
            );
            if can_manage_rubrics {
                let _ = write!(
                    content,
                    "  <a href=\"{ctx_prefix}/rubrics\" role=\"button\" class=\"Button Button--primary add_rubric_link\">\n\
                         <i class=\"icon-add\" style=\"margin-right: 7px;\"></i>\n\
                         Add Rubric\n\
                       </a>\n"
                );
            }
            content.push_str("</div>\n");
        } else if can_manage_rubrics {
            right_side = Some(format!(
                "<a href=\"{ctx_prefix}/rubrics\" role=\"button\" class=\"btn button-sidebar-wide add_rubric_link\">\n\
                   <i class=\"icon-add\"></i>\n\
                   Add Rubric\n\
                 </a>\n"
            ));
        }

        let sr_h1 = if ctx_type == "Course" {
            "Course Rubrics"
        } else {
            "Account Rubrics"
        };
        let _ = write!(
            content,
            "<h1 class=\"screenreader-only\">{sr_h1}</h1>\n\
             <a href=\"{ctx_prefix}/rubrics\" id=\"add_rubric_url\" style=\"display: none;\">&nbsp;</a>\n"
        );
        if ctx_type == "Account" {
            content.push_str("<div id=\"rubric_management\"></div>\n");
        }
        content.push_str("<div id=\"rubrics\" class=\"raw_listing\">\n  <ul>\n");
        for r in &rubrics {
            let r_title = r.title.as_deref().unwrap_or("");
            let r_title_esc = escape_html(r_title);
            let grading_cnt = grading_counts.get(&r.id).copied().unwrap_or(0);
            // `can_do(rubric, :update)` checks the rubric's own context
            let own_ctx = r.context_type.as_deref() == Some(ctx_type) && r.context_id == Some(ctx_id);
            let ctx_edit = if own_ctx {
                can_rubric_ctx_edit
            } else {
                // `rubrics.context_id` is NOT NULL
                let aid = r.context_id.unwrap_or_default();
                let acct = page::AccountShell::load(req, shell, aid, &["manage_rubrics", "manage_assignments_edit"]).await?;
                acct.can("manage_rubrics") || acct.can("manage_assignments_edit")
            };
            let can_update = !r.read_only.unwrap_or(false) && grading_cnt < 2 && ctx_edit;
            let crit_len = match super::rubrics_api::decode_rubric_data(r.data.as_deref())? {
                Value::Array(arr) => arr.len(),
                _ => 0,
            };
            let crit_label = if crit_len == 1 {
                "1 criterion".to_string()
            } else {
                format!("{crit_len} criteria")
            };
            let pts_label = r.points_possible.map(|p| {
                let s = round_if_whole(p);
                if (p - 1.0).abs() < 1e-9 {
                    "1 point possible".to_string()
                } else {
                    format!("{s} points possible")
                }
            });
            let _ = write!(
                content,
                "    <li class=\"hover-container\">\n\
                       <a href=\"{ctx_prefix}/rubrics/{}\" class=\"title\">{r_title_esc}</a>\n\
                       <span class=\"links\">\n",
                r.id,
            );
            if can_update {
                let _ = write!(
                    content,
                    "        <a href=\"{ctx_prefix}/rubrics/{}#edit\" class=\"hide-till-hover\" title=\"Edit Rubric: {r_title_esc}\" aria-label=\"Edit Rubric: {r_title_esc}\"><i class=\"icon-edit standalone-icon\"></i></a>\n",
                    r.id,
                );
            }
            if can_manage_rubrics {
                let _ = write!(
                    content,
                    "        <a href=\"{ctx_prefix}/rubrics/{}\" class=\"delete_rubric_link hide-till-hover\" title=\"Delete Rubric: {r_title_esc}\" aria-label=\"Delete Rubric: {r_title_esc}\"><i class=\"icon-end standalone-icon\"></i></a>\n",
                    r.id,
                );
            }
            let _ = write!(
                content,
                "      </span>\n\
                       <span class=\"details\">\n\
                         {crit_label}<br/>\n\
                         {}\n\
                       </span>\n\
                     </li>\n",
                pts_label.as_deref().unwrap_or(""),
            );
        }
        let _ = write!(
            content,
            "  </ul>\n\
               <div style=\"display: none;\" id=\"rubric_parameters\">\n\
                 <input type=\"hidden\" name=\"rubric_association[association_type]\" value=\"{ctx_type}\"/>\n\
                 <input type=\"hidden\" name=\"rubric_association[association_id]\" value=\"{ctx_id}\"/>\n\
                 <input type=\"hidden\" name=\"rubric_association[purpose]\" value=\"bookmark\"/>\n\
               </div>\n\
               <span class=\"current_user_id\" style=\"display: none;\">{me}</span>\n\
               <a href=\"{ctx_prefix}/rubrics\" class=\"add_rubric_association_url\" style=\"display: none;\">&nbsp;</a>\n\
             </div>\n\
             <div id=\"rubric_attic\" style=\"display: none;\"></div>\n"
        );
        render_find_outcome_partial(&mut content, &ctx_prefix);
        render_legacy_rubric_partial(
            &mut content,
            &ctx_prefix,
            &shell.base_url,
            None,
            &[],
            false,
            false,
            true,
            false,
            non_scoring_rubrics,
            range_rating_enabled,
            &[],
            &find_img,
            &comment_img,
        )?;
        content.push_str(RUBRIC_CRITERION_DIALOG_HTML);

        Ok(Page {
            title: Some("Rubrics".into()),
            js_bundles: vec!["edit_rubric", "rubrics_index"],
            css_bundles: vec!["learning_outcomes", "proficiency_table", "side_tabs_table"],
            env,
            crumbs: vec![Crumb::text("Rubrics")],
            active_tab: Some("rubrics".into()),
            context_in_env: true,
            content,
            right_side,
            ..Page::default()
        })
    }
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
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let course_id = course_param(&req, &raw_course).await?;
    // `@context.linked_learning_outcomes.find(params[:id])`
    let outcome_id = crate::api::find::find_id(&raw_outcome)?;
    if req.params.get("sort").is_some() || req.params.get("page").is_some() {
        return Err(Fallback("outcomes#show sort/page"));
    }
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, COURSE_OUTCOMES_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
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
    // `linked_learning_outcomes.find` comes before `authorized_action`
    let outcome = match outcome_id {
        Some(id) => writes::find_course_linked_outcome(pool, course_id, id).await?,
        None => None,
    };
    let Some(outcome) = outcome else {
        let p = ctx.page(Page { env, active_tab: Some("outcomes".into()), ..Page::default() });
        return page::error_pages::not_found_in_context(&req, &shell, &headers, p).await;
    };
    if !ctx.can("manage_outcomes") {
        let opts = crate::routes::discussions::pages::CourseUnauthOpts { env, active_tab: Some("outcomes"), ..Default::default() };
        return crate::routes::discussions::pages::render_course_unauthorized(&req, &shell, ctx, &headers, opts).await;
    }
    let alignments = writes::outcome_active_alignments_for_course(pool, outcome.id, course_id).await?;
    let results = writes::outcome_active_results_for_course(pool, outcome.id, course_id).await?;
    if results.len() > 10 {
        return Err(Fallback("outcomes#show pagination"));
    }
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
        active_tab: Some("outcomes".into()),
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
        <div><label id='rating_form_score_label' class="rating_form_label">Rating Score</label></div>
        <span id='rating_form_max_score_label' hidden>Rating max score</span>
        <input id="points" aria-labelledby="rating_form_score_label" type="text" size="2" name="points" class="no-margin-bottom span1" />
        <span class="range_rating">to > <input aria-label="Rating min score" type="text" size="2" name="min_points" class="no-margin-bottom span1 min_points" placeholder="min"/></span>pts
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
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let raw_user = crate::api::format::html_id(&raw_user, "outcomes#user_outcome_results non-html format suffix")?;
    let course_id = course_param(&req, &raw_course).await?;
    // `@context.users.find(user_id)`
    let user_id = crate::api::find::find_id(raw_user)?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, COURSE_OUTCOMES_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let found = match user_id {
        Some(id) => writes::course_user_for_outcome_results(pool, course_id, id).await?,
        None => None,
    };
    // `@context.users.find(user_id)` comes before `authorized_action`
    let Some((user_id, name_opt, short_opt)) = found else {
        let p = ctx.page(Page { active_tab: Some("outcomes".into()), ..Page::default() });
        return page::error_pages::not_found_in_context(&req, &shell, &headers, p).await;
    };
    if !ctx.can("manage") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course_id, Some("outcomes"))));
    }
    let user_name = name_opt.unwrap_or_default();
    let user_short_name = short_opt
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&user_name);

    // `app/views/outcomes/user_outcome_results.html.erb:20`:
    // `chain = (@context.account_chain rescue [@domain_root_account]).select { |a| can_do(a, @current_user, :manage) }`
    let managed_chain = if ctx.can("read_as_admin") {
        let chain = canvas_db::lti_rows::account_chain(pool, ctx.course.account_id).await?;
        if chain.is_empty() {
            vec![]
        } else {
            let mut scope = canvas_policy::load::Scope::default();
            scope.users.push(canvas_policy::ids::UserId(shell.user.id));
            scope.accounts.push(canvas_policy::ids::AccountId(shell.site_admin));
            scope.accounts.push(canvas_policy::ids::AccountId(shell.root.id));
            for a in &chain {
                scope.accounts.push(canvas_policy::ids::AccountId(a.id));
            }
            let facts = canvas_policy::load::load(pool, &scope).await?;
            let fenv = FlagEnv {
                pool,
                registry: &req.ctx.app.flags,
                site_admin_id: Some(shell.site_admin),
                domain_root_account_id: Some(shell.root.id),
                local: req.ctx.app.test_mode,
            };
            let mut pflags = crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags);
            let now = req.ctx.clock.now_naive();
            let me_id = canvas_policy::ids::UserId(shell.user.id);
            let ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
            let grants: Vec<bool> = pflags
                .settle(&fenv, |features| {
                    let pol = canvas_policy::Policy::new(&facts, features, now);
                    ids.iter()
                        .map(|&aid| {
                            facts
                                .accounts
                                .get(&canvas_policy::ids::AccountId(aid))
                                .is_some_and(|acc| pol.grants(acc, Some(me_id), "manage"))
                        })
                        .collect()
                })
                .await?;
            chain
                .into_iter()
                .zip(grants)
                .filter_map(|(a, ok)| ok.then_some(a))
                .collect()
        }
    } else {
        vec![]
    };

    let outcomes = writes::course_associated_outcomes(pool, course_id).await?;
    let outcome_ids: Vec<i64> = outcomes.iter().map(|o| o.id).collect();
    let results = writes::user_outcome_results_for_outcomes(pool, user_id, &outcome_ids).await?;

    let mut by_outcome: HashMap<i64, Vec<&db::LearningOutcomeResultRow>> = HashMap::new();
    for r in &results {
        if let Some(oid) = r.learning_outcome_id {
            by_outcome.entry(oid).or_default().push(r);
        }
    }

    let mut right_side = String::from("<div class=\"rs-margin-bottom\">\n");
    if !managed_chain.is_empty() {
        let _ = writeln!(
            right_side,
            "    See {}&#39;s results for:\n    <ul>",
            escape_html(user_short_name)
        );
        for acc in &managed_chain {
            let _ = writeln!(
                right_side,
                "      <li><a href=\"/accounts/{}/outcomes/users/{user_id}\">{}</a></li>",
                acc.id,
                escape_html(&acc.name)
            );
        }
        right_side.push_str("    </ul>\n");
    }
    right_side.push_str(
        "  </div>\n  <div class=\"show_all_artificts\">\n    <a href=\"#\" class=\"btn button-sidebar-wide\" id=\"show_all_artifacts_link\">Show All Artifacts</a>\n    <a href=\"#\" class=\"btn button-sidebar-wide\" id=\"hide_unassessed_outcomes_link\">Hide Unassessed Outcomes</a>\n  </div>\n",
    );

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
        active_tab: Some("outcomes".into()),
        context_in_env: false,
        content,
        right_side: Some(right_side),
        ..Page::default()
    });
    page::render(&req, &shell, page_spec).await
}
