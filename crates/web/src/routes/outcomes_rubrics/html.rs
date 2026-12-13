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
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_rubrics_page(req, course_id, None, headers)).await
}

pub async fn course_rubrics_show(
    State(app): State<AppState>,
    Path((course_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| course_rubrics_page(req, course_id, Some(id), headers)).await
}

pub async fn account_rubrics_index(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| account_rubrics_page(req, account_id, None, headers)).await
}

pub async fn account_rubrics_show(
    State(app): State<AppState>,
    Path((account_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| account_rubrics_page(req, account_id, Some(id), headers)).await
}

pub async fn user_rubrics_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| user_rubrics_page(req, user_id, None, headers)).await
}

pub async fn user_rubrics_show(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        user_rubrics_page(req, user_id, Some((id, facts)), headers)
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
        // A newly created record serializes in assignment order.
        calc_json = json!({
            "id": cm.id,
            "calculation_method": cm.calculation_method,
            "calculation_int": cm.calculation_int,
            "context_type": cm.context_type,
            "context_id": cm.context_id,
        });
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

    let mastery_scales = flag_on_target(&fenv, &root_t, "account_level_mastery_scales").await?;
    // Load role overrides before ensure_root_outcome_group can write.
    let roles = if mastery_scales
        && (ctx.can("manage_proficiency_calculations") || ctx.can("manage_proficiency_scales"))
    {
        let call = crate::api::Call {
            ctx: req.ctx.clone(),
            params: req.params.clone(),
            enc: Default::default(),
            origin: req.base_url(),
        };
        crate::routes::accounts::available_roles_json(&call, account_id).await?
    } else {
        vec![]
    };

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
                "ROOT",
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
        for (key, right) in [
            (
                "PROFICIENCY_CALCULATION_METHOD_ENABLED_ROLES",
                "manage_proficiency_calculations",
            ),
            ("PROFICIENCY_SCALES_ENABLED_ROLES", "manage_proficiency_scales"),
        ] {
            let enabled = roles
                .iter()
                .filter(|role| ctx.can(right) && role["permissions"][right]["enabled"] == true)
                .map(|role| {
                    // role_json(skip_permissions: true) retains the empty map.
                    let mut summary = role.clone();
                    summary["permissions"] = json!({});
                    summary
                })
                .collect();
            env.insert(key.into(), Value::Array(enabled));
        }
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
    headers: axum::http::HeaderMap,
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
        let rubric = if let Some(rid) = rubric_id_num {
            let Some(rubric) = db::find_bookmarked_rubric(pool, "Course", course_id, rid).await? else {
                let page = ctx.page(Page {
                    env,
                    context_in_env: true,
                    active_tab: Some("rubrics".into()),
                    ..Page::default()
                });
                return page::error_pages::not_found_in_context(&req, &shell, &headers, page).await;
            };
            Some(rubric)
        } else {
            None
        };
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
            rubric,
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
    headers: axum::http::HeaderMap,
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
        let rubric = if let Some(rid) = rubric_id_num {
            let Some(rubric) = db::find_bookmarked_rubric(pool, "Account", account_id, rid).await? else {
                let page = ctx.page(Page {
                    env,
                    context_in_env: true,
                    active_tab: Some("rubrics".into()),
                    ..Page::default()
                });
                return page::error_pages::not_found_in_context(&req, &shell, &headers, page).await;
            };
            Some(rubric)
        } else {
            None
        };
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
            rubric,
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

/// `User` grants `:read` or `:read_as_admin` to `me`.
async fn viewer_reads_user(req: &Req, me: i64, target: i64) -> Result<bool, Fallback> {
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::{AccountId, UserId};
    let pool = req.ctx.app.db.default_pool();
    let site_admin = crate::site_admin::id(&req.ctx).await?;
    let root = req.ctx.domain_root_account.id;
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target)],
        accounts: vec![AccountId(site_admin), AccountId(root)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let env = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(root),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    Ok(crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags)
        .settle(&env, |features| {
            let p = canvas_policy::Policy::new(&facts, features, now);
            let u = &facts.users[&UserId(target)];
            p.grants(u, Some(UserId(me)), "read") || p.grants(u, Some(UserId(me)), "read_as_admin")
        })
        .await?)
}

async fn user_rubrics_page(
    req: Req,
    raw_user: String,
    show: Option<(String, crate::rescue::RequestFacts)>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_user)?;
    let rubric_id_opt = show.as_ref().map(|(id, _)| id);
    let rubric_id_opt = match rubric_id_opt {
        Some(r) => Some(crate::api::format::html_id(&r, "rubrics#show non-html format suffix")?.to_string()),
        None => None,
    };
    let is_show = rubric_id_opt.is_some();
    let target_uid = user_param(&req, &raw_user).await?;
    let shell = Shell::load(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(target_user) = canvas_db::outcomes_rubrics_writes::find_user_basic(pool, target_uid).await? else {
        // gone since `require_context` found it
        return Err(Fallback::NOT_FOUND);
    };
    // `User` `:manage` is granted to the user alone
    if target_uid != shell.user.id {
        // `js_env` names the partner context only when the viewer can
        // `:read` or `:read_as_admin` the user.
        let current = viewer_reads_user(&req, shell.user.id, target_uid).await?.then(|| {
            json!({
                "id": target_uid.to_string(),
                "name": target_user.name,
                "type": "User",
                "url": format!("{}/users/{target_uid}", shell.base_url),
            })
        });
        return crate::routes::groups_collab::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            Box::new(move |p| Page {
                user_current_context: current,
                // `@context` is a User: its feature flags read false
                context_features: Some([false, false]),
                js_env_from_view: true,
                context_in_env: true,
                context_asset: Some(format!("user_{target_uid}")),
                ..p
            }),
            None,
            Some("rubrics"),
            false,
        )
        .await;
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
    let root = ensure_root_outcome_group(
        &req,
        "Account",
        shell.root.id,
        shell.root.name.as_deref().unwrap_or("ROOT"),
        shell.root.id,
    )
    .await?;
    env.insert(
        "ROOT_OUTCOME_GROUP".into(),
        outcome_group_json(&root, None, false, false),
    );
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
        // RubricsController asks the User itself to resolve the scale.
        crate::after_write::note_context("User", target_uid);
        crate::after_write::note_team("evaluate");
        crate::after_write::note_page(Page {
            env,
            active_tab: Some("rubrics".into()),
            user_current_context: Some(json!({
                "id": target_uid.to_string(),
                "name": shell.user.name,
                "type": "User",
                "url": format!("{}/about/{target_uid}", shell.base_url),
            })),
            context_in_env: true,
            context_asset: Some(format!("user_{target_uid}")),
            ..Page::default()
        });
        return Err(crate::after_write::page_exception(
            crate::after_write::RubyError {
                class: "NoMethodError",
                message: "undefined method 'resolved_outcome_proficiency' for an instance of User".into(),
            },
            crate::page::error_pages::ErrorAt::new("User", target_uid, Some("rubrics")),
        ));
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
    let find_img = assets.path_to_asset("images/find.png");
    let comment_img = assets.path_to_asset("images/rubric_comment.png");
    let me = shell.user.id;

    if let (Some(rid), Some((_, facts))) = (rubric_id_num, &show) {
        let Some(_rubric) = db::find_bookmarked_rubric(pool, "User", target_uid, rid).await? else {
            crate::after_write::note_page(Page { env, ..Page::default() });
            return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(
                "User",
                target_uid,
                Some("rubrics"),
            )));
        };
        // `app/views/rubrics/show.html.erb:39` calls `@context.root_account.feature_enabled?(:instui_nav)`,
        // which raises `ActionView::Template::Error` (`NoMethodError: undefined method 'root_account' for an instance of User`).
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
        // what the action and the view had set when the template raised
        let page = Page {
            env,
            css_bundles: vec!["learning_outcomes"],
            js_bundles: vec!["edit_rubric", "rubrics_show"],
            body_classes: vec!["full-width", "rubrics"],
            active_tab: Some("rubrics".into()),
            user_current_context: Some(json!({
                "id": target_uid.to_string(),
                "name": shell.user.name,
                "type": "User",
                "url": format!("{}/about/{target_uid}", shell.base_url),
            })),
            context_in_env: true,
            context_features: Some([false, false]),
            context_asset: Some(format!("user_{target_uid}")),
            ..Page::default()
        };
        return crate::rescue::server_error(&req, &shell, facts, &act, &raised, page).await;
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
    render_find_outcome_partial(&shell.locale, &mut content, &format!("/accounts/{}", shell.root.id));
    render_legacy_rubric_partial(
        &shell.locale,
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
    content.push_str(&rubric_criterion_dialog(&shell.locale));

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
    locale: &str,
    out: &mut String,
    criterion: Option<&Value>,
    rubric: Option<&db::RubricRow>,
    edit_view: bool,
    range_rating_enabled: bool,
    learning_outcome_ids: &[i64],
    comment_img: &str,
) -> Result<(), Fallback> {
    // ERB interpolates `criterion.id`, so a numeric id renders as its digits.
    let label_assessor_comments = escape_html(&crate::i18n::t_inferred(
        locale,
        "This area will be used by the assessor to leave comments related to this criterion.",
        &[],
    ));
    let label_linked_outcome = escape_html(&crate::i18n::t_inferred(
        locale,
        "This criterion is linked to a Learning Outcome",
        &[],
    ));
    let label_edit_criterion_description =
        escape_html(&crate::i18n::t_inferred(locale, "Edit criterion description", &[]));
    let default_description = crate::i18n::t(
        locale,
        "shared.rubric_criterion.defaults.description",
        "Description of criterion",
        &[],
    );
    let label_description_of_criterion = escape_html(&crate::i18n::t_inferred(locale, "description of criterion", &[]));
    let label_delete_criterion_row = escape_html(&crate::i18n::t_inferred(locale, "Delete criterion row", &[]));
    let label_additional_comments = escape_html(&crate::i18n::t_inferred(locale, "Additional Comments", &[]));
    let label_criterion_ratings = escape_html(&crate::i18n::t_inferred(locale, "criterion ratings", &[]));
    let label_criterion_points = escape_html(&crate::i18n::t_inferred(locale, "criterion points", &[]));
    let label_delete_rating = escape_html(&crate::i18n::t_inferred(locale, "Delete rating", &[]));
    let label_edit_rating = escape_html(&crate::i18n::t_inferred(locale, "Edit rating", &[]));
    let label_add_rating = escape_html(&crate::i18n::t_inferred(locale, "Add rating", &[]));
    let label_points = escape_html(&crate::i18n::t_inferred(locale, "Points", &[]));
    let label_range = escape_html(&crate::i18n::t_inferred(locale, "Range", &[]));
    let range_to = escape_html(&crate::i18n::t_inferred(locale, "to", &[]));
    let threshold_label = escape_html(&crate::i18n::before_label(
        locale,
        &crate::i18n::t(locale, "shared.rubric_criterion.labels.threshold", "threshold", &[]),
    ));
    let pts_label = escape_html(&crate::i18n::t_inferred(locale, "pts", &[]));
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
        .unwrap_or(&default_description);
    // `n((criterion.mastery_points rescue 5))`: 5 only without a criterion;
    // a criterion with no mastery_points renders `n(nil)`, which is blank.
    let mastery_pts = match criterion {
        None => Some(5.0),
        Some(c) => match c.get("mastery_points") {
            None | Some(Value::Null) => None,
            Some(v) => json_as_f64(v),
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
               aria-label=\"{label_description_of_criterion}\">\n\
             <div class=\"criterion_description_container\">\n\
               <div class=\"description_content\">\n\
                 <span class=\"outcome_sr_content\" aria-hidden=\"{}\">\n\
                   <i class=\"learning_outcome_flag icon-outcomes\" aria-hidden=\"true\"></i>\n\
                   <span class=\"screenreader-only\">{label_linked_outcome}</span>\n\
                 </span>\n\
                 <span role=\"text\">\n\
                   <span class=\"description description_title\">{}</span>\n\
                   <span class=\"learning_outcome_id\" style=\"display: none;\">{lo_id_str}</span>\n\
                   <span class=\"criterion_id\" style=\"display: none;\">{}</span>\n\
                   <div class=\"long_description small_description\">{long_desc}</div>\n\
                   <div role=\"text\" class=\"threshold toggle_for_hide_points \">\n\
                     {threshold_label}\n\
                     {}\n\
                   </div>\n\
                 </span>\n\
                 <div class=\"hide_when_learning_outcome {range_vis_cls}\">\n\
                   <div class=\"criterion_use_range_div editing toggle_for_hide_points \">\n\
                     <label class=\"criterion_range_label\" aria-label=\"{label_range}\">\n\
                       <input type=\"checkbox\" class=\"criterion_use_range\" {range_checked}/>\n\
                       <span aria-hidden=\"true\">{label_range}</span>\n\
                     </label>\n\
                   </div>\n\
                 </div>\n\
               </div>\n\
               <div class=\"links editing\">\n",
        escape_html(tr_id),
        learning_outcome_id.is_none(),
        escape_html(desc),
        escape_html(cid_str),
        span_points(
            locale,
            "shared.rubric_criterion.points",
            &format!("<span class=\"mastery_points\">{}</span>", mastery_pts.map(format_criterion_number).unwrap_or_default()),
        ),
    );
    if learning_outcome_id.is_none() {
        let _ = write!(
            out,
            "        <a href=\"#\" class=\"edit_criterion_link\" role=\"button\"><i class=\"icon-edit standalone-icon\"></i><span class=\"screenreader-only\">{label_edit_criterion_description}</span></a>\n"
        );
    }
    if should_show_delete || rubric.is_none() {
        let _ = write!(
            out,
            "        <a href=\"#\" class=\"delete_criterion_link\" role=\"button\"><i class=\"icon-trash standalone-icon\"></i><span class=\"screenreader-only\">{label_delete_criterion_row}</span></a>\n"
        );
    }
    let _ = write!(
        out,
        "      </div>\n    </div>\n  </td>\n  <td style=\"padding: 0;\" aria-label=\"{label_criterion_ratings}\">\n"
    );

    let ratings_style = if free_form { "display: none;" } else { "" };
    let _ = writeln!(out, "    <div class=\"ratings\" style=\"{ratings_style}\">");

    let default_ratings = vec![
        json!({"id": "blank", "description": crate::i18n::t(locale, "shared.rubric_criterion.full_marks", "Full Marks", &[]), "long_description": "", "points": 5.0}),
        json!({"id": "blank_2", "description": crate::i18n::t(locale, "shared.rubric_criterion.no_marks", "No Marks", &[]), "long_description": "", "points": 0.0}),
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
                             <span class=\"range_rating\" style=\"{range_style}\">{range_to} ><span class=\"min_points\">{}</span></span> {pts_label}\n\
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
                             <a href=\"#\" class=\"edit_rating_link\" role=\"button\" aria-label=\"{label_edit_rating}\">\n\
                               <i class=\"icon-edit standalone-icon\" aria-hidden=\"true\"></i>\n\
                             </a>\n\
                             <a href=\"#\" class=\"delete_rating_link\" role=\"button\" aria-label=\"{label_delete_rating}\" {del_aria} >\n\
                               <i class=\"icon-trash standalone-icon\" aria-hidden=\"true\"></i>\n\
                             </a>\n\
                           </div>\n"
            );
        }
        out.push_str("        </div>\n");
        if learning_outcome_id.is_none() && !last_rating {
            let _ = write!(
                out,
                "        <div class=\"editing links add_rating_link\">\n\
                   <a href=\"#\" class=\"add_rating_link_after\" aria-label=\"{label_add_rating}\" role=\"button\"><i class=\"icon-add icon-Solid\"></i></a>\n\
                 </div>\n"
            );
        }
        out.push_str("      </div>\n    </div>\n");
    }
    let custom_style = if free_form { "" } else { "display: none;" };
    let pts_rounded = round_if_whole(crit_pts);
    let edit_points = span_points(
        locale,
        "shared.rubric_criterion.points",
        &format!("<input type=\"text\" aria-label=\"{label_points}\" value=\"{pts_rounded}\" class=\"criterion_points span1 no-margin-bottom\" />"),
    );
    let display_points = span_points(
        locale,
        "shared.rubric_criterion.points",
        &format!("<span class=\"display_criterion_points\">{pts_rounded}</span>"),
    );
    let _ = write!(
        out,
        "    </div>\n\
             <div style=\"{custom_style} font-size: 0.8em; margin: 5px;\" class=\"custom_ratings\">\n\
               {label_assessor_comments}\n\
             </div>\n\
           </td>\n\
           <td class=\"nobr points_form toggle_for_hide_points \" aria-label=\"{label_criterion_points}\">\n\
             <div class=\"editing\" style=\"white-space: normal\">\n\
               <span style=\"white-space: nowrap; font-size: 0.8em\">\n\
                 {edit_points}\n\
               </span><br />\n\
             </div>\n\
             <div class=\"displaying\" role=\"text\">\n\
               <span style=\"white-space: nowrap;\">\n\
                 <span class=\"criterion_rating_points_holder\" style=\"display: none;\">\n\
                   <span class=\"criterion_rating_points\">&nbsp;</span> /\n\
                 </span>\n\
                 {display_points}<br />\n\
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
            "      <a href=\"#\" class=\"no-hover criterion_comments_link\" title=\"{label_additional_comments}\">\n\
                     <img alt=\"{label_additional_comments}\" src=\"{}\" />\n\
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
    locale: &str,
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
    let title_default = crate::i18n::t(locale, "shared.rubric.defaults.rubric_title", "Some Rubric", &[]);
    let title_input = rubric
        .and_then(|r| r.title.as_deref())
        .unwrap_or(&title_default);
    let label_in_use = escape_html(&crate::i18n::t(locale, "shared.rubric.messages.rubric_in_use2", "You've already rated students with this rubric.  Any major changes could affect their assessment results.", &[]));
    let label_skip_outcomes = escape_html(&crate::i18n::t_inferred(locale, "Don't post Outcomes results to Learning Mastery Gradebook", &[]));
    let label_locked = escape_html(&crate::i18n::t(locale, "shared.rubric.messages.locked", "Can't change a rubric once you've started using it.", &[]));
    let label_free_form_comments = escape_html(&crate::i18n::t_inferred(locale, "I'll write free-form comments when assessing students", &[]));
    let label_hide_score_total_for_assessment_resu = escape_html(&crate::i18n::t_inferred(locale, "Hide score total for assessment results", &[]));
    let label_use_this_rubric_for_assignment_gradi = escape_html(&crate::i18n::t(locale, "shared.rubric.labels.grading_rubric", "Use this rubric for assignment grading", &[]));
    let label_rubric_criteria_configuration = escape_html(&crate::i18n::t_inferred(locale, "Rubric criteria configuration", &[]));
    let label_remove_points_from_rubric = escape_html(&crate::i18n::t_inferred(locale, "Remove points from rubric", &[]));
    let label_please_include_a_title = escape_html(&crate::i18n::t_inferred(locale, "Please include a title", &[]));
    let label_find_existing_rubric = escape_html(&crate::i18n::t(
        locale,
        "shared.rubric.titles.find_existing_rubric",
        "Find Existing Rubric",
        &[],
    ));
    let label_rubric_configuration = escape_html(&crate::i18n::t_inferred(locale, "Rubric configuration", &[]));
    let label_find_another_rubric = escape_html(&crate::i18n::t(
        locale,
        "shared.rubric.links.find_another_rubric",
        "Find Another Rubric",
        &[],
    ));
    let label_find_a_rubric = escape_html(&crate::i18n::t(
        locale,
        "shared.rubric.links.find_a_rubric",
        "Find a Rubric",
        &[],
    ));
    let label_delete_rubric = escape_html(&crate::i18n::t(
        locale,
        "shared.rubric.links.delete",
        "Delete Rubric",
        &[],
    ));
    let label_total_points = escape_html(&crate::i18n::before_label(
        locale,
        &crate::i18n::t(locale, "shared.rubric.labels.total_points", "Total Points", &[]),
    ));
    let label_create_rubric = escape_html(&crate::i18n::t(
        locale,
        "shared.rubric.buttons.create",
        "Create Rubric",
        &[],
    ));
    let label_find_rubric = escape_html(&crate::i18n::t(
        locale,
        "shared.rubric.links.find_rubric",
        "Find Rubric",
        &[],
    ));
    let label_edit_rubric = escape_html(&crate::i18n::t(locale, "shared.rubric.links.edit", "Edit Rubric", &[]));
    let label_criteria = escape_html(&crate::i18n::t(
        locale,
        "shared.rubric.headers.criteria",
        "Criteria",
        &[],
    ));
    let label_ratings = escape_html(&crate::i18n::t(locale, "shared.rubric.headers.ratings", "Ratings", &[]));
    let label_rubric = escape_html(&crate::i18n::t(locale, "shared.rubric.rubric", "Rubric", &[]));
    let label_title_colon = escape_html(&crate::i18n::t(locale, "shared.rubric.title", "Title:", &[]));
    let label_title = crate::i18n::t(locale, "shared.rubric.rubric_title", "Title", &[]);
    let label_cancel = escape_html(&crate::i18n::t(locale, "buttons.cancel", "Cancel", &[]));
    let label_pts = escape_html(&crate::i18n::t(locale, "shared.rubric.headers.points", "Pts", &[]));
    let title_disp = rubric.and_then(|r| r.title.as_deref()).unwrap_or(&label_title);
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
    // `ot(:out_of, "%{points} *out of %{total}*", points: capture {..}, wrapper:)`
    let out_of = crate::i18n::t_wrapped(
        locale,
        "shared.rubric.out_of",
        "%{points} *out of %{total}*",
        &[("points", "\u{E000}"), ("total", total_pts.as_str())],
        &["<span class=\"assessing\">\\1</span>"],
    )
    .replace('\u{E000}', &format!("<span class=\"rubric_total\">{total_pts}</span>"));

    let _ = write!(
        out,
        "<div class=\"rubric_container rubric  \" id=\"{div_id}\" style=\"{div_style}\">\n\
           <div class=\"screenreader-only rubric-screenreader-title\">\n\
             <h2>{label_rubric}</h2>\n\
           </div>\n\
           <div class=\"rubric_title\">\n\
             <div class=\"editing\" style=\"text-align: left\">\n\
               <label class=\"rubric-title-label\">\n\
                 {label_title_colon}\n\
                 <input id=\"rubric-title\" type=\"text\" class=\"no-margin-bottom\" name=\"title\"\n\
                       value=\"{}\" style=\"width: 200px;\" maxlength=\"255\" />\n\
               </label>\n\
               <a href=\"{search_url}\" style=\"display: none;\" aria-hidden=\"true\">\n\
                 <img alt=\"\" src=\"{}\" /> {label_find_rubric}\n\
               </a>\n\
               <div class=\"editing\">\n\
                 <i class=\"icon-warning icon-Solid title_error_message\"\n\
                   aria-hidden=\"true\"\n\
                   style=\"color: #AE1B1F; padding: 5px 0 5px 35px; vertical-align: middle; font-weight: normal;\n\
                           display: none; align-items: center; gap: 5px; font-size: 14px;\">\n\
                   {label_please_include_a_title}\n\
                 </i>\n\
               </div>\n\
             </div>\n\
             <div class=\"editing\">\n\
               <a href=\"{search_url}\" class=\"find_rubric_link icon-search\" role=\"button\"\n\
                  style=\"{find_link_style}\" title=\"{label_find_existing_rubric}\">{label_find_a_rubric}</a>\n\
             </div>\n\
             <div class=\"displaying\">\n\
               <span class=\"title\" tabindex=\"-1\">{}</span>\n\
             </div>\n\
             <div class=\"has-assessments-warning\" style=\"display: none;\">\n\
               {label_in_use}\n\
             </div>\n\
             <div style=\"{links_style}\" class=\"links displaying pull-right\">\n\
               <a href=\"{ctx_prefix}/rubrics/{rubric_id_tpl}\"\n\
                  class=\"{copy_edit_cls} edit_rubric_link no-print no-hover\"\n\
                  style=\"{find_link_style}\" title=\"{label_edit_rubric}\" aria-label=\"{label_edit_rubric}\" role=\"button\"><i class=\"icon-edit standalone-icon\"></i></a>\n\
               <a href=\"{search_url}\" class=\"find_rubric_link no-print no-hover\"\n\
                  style=\"{find_link_style}\" title=\"{label_find_another_rubric}\" aria-label=\"{label_find_another_rubric}\" role=\"button\"><i class=\"icon-search standalone-icon\"></i></a>\n\
               <a href=\"{delete_href}\" class=\"delete_rubric_link no-print no-hover\"\n\
                  style=\"{find_link_style}\" title=\"{label_delete_rubric}\" aria-label=\"{label_delete_rubric}\" role=\"button\"><i class=\"icon-trash standalone-icon\"></i></a>\n\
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
               <span style=\"{locked_span_style}\">{label_locked}</span>\n\
               <a href=\"{delete_url_href}\" class=\"delete_rubric_url\" style=\"display: none;\">&nbsp;</a>\n\
             </div>\n\
           </div>\n\
           <table class=\"rubric_table\">\n\
             <caption><div class=\"screenreader-only\"><span class=\"title\">{}</span></div></caption>\n\
             <thead>\n\
               <tr>\n\
                 <th scope=\"col\">{label_criteria}</th>\n\
                 <th scope=\"col\">{label_ratings}</th>\n\
                 <th scope=\"col\" class=\"toggle_for_hide_points \">{label_pts}</th>\n\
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
                locale,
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
        locale,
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
           <div class=\"rubric-footer\" aria-label=\"{label_rubric_criteria_configuration}\">\n\
             <div class=\"editing pull-left\">\n\
               <span id=\"add_criterion_holder\" class=\"criterion_link\"></span>\n\
             </div>\n\
             <div class=\"total_points_holder toggle_for_hide_points \" style=\"\">\n\
               <span role=\"text\">{label_total_points}\n\
                 {out_of}\n\
               </span>\n\
             </div>\n\
           </div>\n\
         </div>\n\
         <div id=\"edit_rubric\" style=\"display: none;\">\n\
           <form id=\"edit_rubric_form\" class=\"edit-rubric-form no-margin-bottom\" aria-label=\"{label_rubric_configuration}\">\n\
             <div class=\"rubric_custom_ratings\" style=\"display: none;\">\n\
               <label>\n\
                 <input type=\"checkbox\" id=\"rubric_custom_rating\" class=\"rubric_custom_rating\" {free_form_checked}/>\n\
                 {label_free_form_comments}\n\
               </label>\n\
             </div>\n"
    );
    if non_scoring_rubrics {
        let _ = write!(
            out,
            "    <div class=\"hide_points\" style=\"display: none;\">\n\
                   <label>\n\
                     <input type=\"checkbox\" id=\"hide_points\" name=\"hide_points\" class=\"hide_points_checkbox\" />\n\
                     {label_remove_points_from_rubric}\n\
                   </label>\n\
                 </div>\n\
                 <div class=\"hide_outcome_results\" style=\"display: none;\">\n\
                   <label>\n\
                     <input type=\"checkbox\" id=\"hide_outcome_results\" class=\"hide_outcome_results_checkbox\" />\n\
                     {label_skip_outcomes}\n\
                   </label>\n\
                 </div>\n"
        );
    }
    let _ = write!(
        out,
        "    <div class=\"rubric_grading\" style=\"display: none;\">\n\
               <label>\n\
                 <input type=\"checkbox\" id=\"grading_rubric\" class=\"grading_rubric_checkbox\" />\n\
                 {label_use_this_rubric_for_assignment_gradi}\n\
               </label>\n\
             </div>\n\
             <div class=\"totalling_rubric\" style=\"display: none;\">\n\
               <label>\n\
                 <input type=\"checkbox\" id=\"totalling_rubric\" class=\"totalling_rubric_checkbox\" />\n\
                 {label_hide_score_total_for_assessment_resu}\n\
               </label>\n\
             </div>\n\
             <div class=\"ic-Action-header ic-Action-header--half-margin\">\n\
               <div class=\"ic-Action-header__Primary\">\n\
                 <button type=\"button\" class=\"Button cancel_button\">{label_cancel}</button>\n\
                 <button type=\"submit\" class=\"Button Button--primary save_button\">{label_create_rubric}</button>\n\
               </div>\n\
             </div>\n\
           </form>\n\
         </div>\n"
    );
    Ok(())
}

fn render_find_outcome_partial(locale: &str, out: &mut String, ctx_prefix: &str) {
    let label_use_this_criterion_for_scoring = escape_html(&crate::i18n::t(
        locale,
        "shared.find_outcome.labels.use_for_scoring",
        "use this criterion for scoring",
        &[],
    ));
    let label_select_and_add_criterion = escape_html(&crate::i18n::t(
        locale,
        "shared.find_outcome.titles.select_and_add_criterion",
        "Select and Add Criterion",
        &[],
    ));
    let label_criterion_ratings = escape_html(&crate::i18n::before_label(
        locale,
        &crate::i18n::t(locale, "shared.find_outcome.labels.criterion_ratings", "Criterion Ratings", &[]),
    ));
    let rating_points = span_points(locale, "shared.find_outcome.points", "<span class=\"points\"></span>");
    let threshold_points = {
        let text = escape_html(&crate::i18n::t(locale, "shared.find_outcome.points_threshold", "threshold: %{points} pts", &[("points", "\u{E000}")]));
        text.replace('\u{E000}', "<span class=\"mastery_points\">&nbsp;</span>")
    };
    let label_add_outcome = escape_html(&crate::i18n::t(
        locale,
        "shared.find_outcome.buttons.add_outcome",
        "Add Outcome",
        &[],
    ));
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
                   <div class=\"outcome blank\" style=\"display: none; cursor: pointer;\" title=\"{label_select_and_add_criterion}\">\n\
                     <div class=\"learning_outcome_id\" style=\"display: none;\"></div>\n\
                     <div class=\"header short_description\" style=\"font-weight: bold; font-size: 1.2em;\"></div>\n\
                     <div class=\"body description\" style=\"margin: 10px 0; font-size: 0.8em;\"></div>\n\
                     <div>{label_criterion_ratings}</div>\n\
                     <table>\n\
                       <tr>\n\
                         <td class=\"rating blank\" style=\"display: none; padding: 2px 5px;\">\n\
                           <div class=\"description\"></div>\n\
                           <div class=\"long_description\" style=\"font-size: 0.8em;\"></div>\n\
                           <div>{rating_points}</div>\n\
                         </td>\n\
                       </tr>\n\
                     </table>\n\
                     <div style=\"font-size: 0.8em; margin-bottom: 10px;\">\n\
                       {threshold_points}\n\
                     </div>\n\
                     <div class=\"button-container\">\n\
                       <button type=\"button\" class=\"btn select_outcome_link\" style=\"float: right; margin: 0 0.5em 0.5em 0.5em;\">{label_add_outcome}</button>\n\
                       <div style=\"float: right; margin-top: 0.5em;\">\n\
                         <input type=\"checkbox\" class=\"criterion_for_scoring\" checked /><label>{label_use_this_criterion_for_scoring}</label>\n\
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
async fn can_edit_bookmark(
    req: &Req,
    shell: &Shell,
    rubric: &db::RubricRow,
    ctx_type: &str,
    ctx_id: i64,
    local_edit: bool,
) -> Result<bool, Fallback> {
    let Some(owner) = rubric.context_id else { return Ok(false) };
    if rubric.context_type.as_deref() == Some(ctx_type) && owner == ctx_id {
        return Ok(local_edit);
    }
    // Rubric#set_policy checks rights in the owner, even when a
    // different course or account has bookmarked the rubric.
    let rights = &["manage_rubrics", "manage_assignments_edit"];
    match rubric.context_type.as_deref() {
        Some("Course") => {
            let other = CourseShell::load(req, shell, owner, rights).await?;
            Ok(other.can("manage_rubrics") || other.can("manage_assignments_edit"))
        }
        Some("Account") => {
            let other = AccountShell::load(req, shell, owner, rights).await?;
            Ok(other.can("manage_rubrics") || other.can("manage_assignments_edit"))
        }
        _ => Ok(false),
    }
}

async fn build_legacy_rubrics_page(
    req: &Req,
    pool: &canvas_db::PgPool,
    shell: &Shell,
    ctx_type: &'static str,
    ctx_id: i64,
    can_manage_rubrics: bool,
    can_manage_assignments_edit: bool,
    instui_nav: bool,
    non_scoring_rubrics: bool,
    range_rating_enabled: bool,
    rubric: Option<db::RubricRow>,
    env: Map<String, Value>,
) -> Result<Page, Fallback> {
    let locale = shell.locale.as_str();
    let label_cannot_modify = escape_html(&crate::i18n::t(
        locale,
        "rubrics.show.rubric_can_not_modify",
        "Rubrics cannot be modified once they have been used in more than one place.",
        &[],
    ));
    let label_delete_rubric = escape_html(&crate::i18n::t(
        locale,
        "rubrics.show.buttons.delete",
        "Delete Rubric",
        &[],
    ));
    let label_edit_rubric = escape_html(&crate::i18n::t(
        locale,
        "rubrics.show.titles.edit_rubric",
        "Edit Rubric",
        &[],
    ));
    let label_add_rubric = escape_html(&crate::i18n::t(
        locale,
        "rubrics.index.buttons.add_rubric",
        "Add Rubric",
        &[],
    ));
    let crumb = crate::i18n::t(locale, "crumbs.rubrics", "Rubrics", &[]);
    let rubrics_heading = escape_html(&crumb);
    let assets = page::assets::get().map_err(Fallback)?;
    let find_img = assets.path_to_asset("images/find.png");
    let comment_img = assets.path_to_asset("images/rubric_comment.png");
    let ctx_prefix = if ctx_type == "Course" {
        format!("/courses/{ctx_id}")
    } else {
        format!("/accounts/{ctx_id}")
    };
    let me = shell.user.id;
    let can_rubric_ctx_edit = can_manage_rubrics || can_manage_assignments_edit;

    if let Some(rubric) = rubric {
        let can_rubric_ctx_edit = can_edit_bookmark(req, shell, &rubric, ctx_type, ctx_id, can_rubric_ctx_edit).await?;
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
                    "<a href=\"#\" class=\"edit_rubric_link Button button-sidebar-wide\"><i class=\"icon-edit\" aria-hidden=\"true\"{icon_style}></i> {label_edit_rubric}</a>"
                );
            } else {
                let _ = write!(action_btns, "{label_cannot_modify}\n");
            }
            if can_delete {
                let del_style = if instui_nav { " style=\"margin-left: 12px\"" } else { "" };
                let icon_style = if instui_nav { " style=\"margin-right: 7px;\"" } else { "" };
                let _ = writeln!(
                    action_btns,
                    "<a href=\"#\"{del_style} class=\"delete_rubric_link Button button-sidebar-wide\"><i class=\"icon-trash\" aria-hidden=\"true\"{icon_style}></i> {label_delete_rubric}</a>"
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
            &shell.locale,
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
        render_find_outcome_partial(&shell.locale, &mut content, &ctx_prefix);
        render_legacy_rubric_partial(
            &shell.locale,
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
        content.push_str(&rubric_criterion_dialog(&shell.locale));

        Ok(Page {
            title: Some(r_title.clone()),
            js_bundles: vec!["edit_rubric", "rubrics_show"],
            css_bundles: vec!["learning_outcomes", "side_tabs_table"],
            env,
            crumbs: vec![
                Crumb::link(crumb, format!("{ctx_prefix}/rubrics")),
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
            let _ = write!(
                content,
                "<div class=\"rubric-header\">\n\
                   <div class=\"rubric-header-left\">\n\
                     <h1 class=\"rubric-title\">{rubrics_heading}</h1>\n\
                   </div>\n"
            );
            if can_manage_rubrics {
                let _ = write!(
                    content,
                    "  <a href=\"{ctx_prefix}/rubrics\" role=\"button\" class=\"Button Button--primary add_rubric_link\">\n\
                         <i class=\"icon-add\" style=\"margin-right: 7px;\"></i>\n\
                         {label_add_rubric}\n\
                       </a>\n"
                );
            }
            content.push_str("</div>\n");
        } else if can_manage_rubrics {
            right_side = Some(format!(
                "<a href=\"{ctx_prefix}/rubrics\" role=\"button\" class=\"btn button-sidebar-wide add_rubric_link\">\n\
                   <i class=\"icon-add\"></i>\n\
                   {label_add_rubric}\n\
                 </a>\n"
            ));
        }

        let sr_h1 = if ctx_type == "Course" {
            escape_html(&crate::i18n::t(
                locale,
                "rubrics.index.course_rubrics",
                "Course Rubrics",
                &[],
            ))
        } else {
            escape_html(&crate::i18n::t(
                locale,
                "rubrics.index.account_rubrics",
                "Account Rubrics",
                &[],
            ))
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
            let ctx_edit = can_edit_bookmark(req, shell, r, ctx_type, ctx_id, can_rubric_ctx_edit).await?;
            let can_update = !r.read_only.unwrap_or(false) && grading_cnt < 2 && ctx_edit;
            let crit_len = match super::rubrics_api::decode_rubric_data(r.data.as_deref())? {
                Value::Array(arr) => arr.len(),
                _ => 0,
            };
            let crit_label = escape_html(&crate::i18n::t_count_inferred(
                locale,
                "1 criterion",
                "%{count} criteria",
                crit_len as i64,
                &[],
            ));
            let pts_label = r.points_possible.map(|p| {
                let value = round_if_whole(p);
                let label = if p.fract() == 0.0 {
                    crate::i18n::t_count(
                        locale,
                        "rubrics.index.points_possible",
                        "1 point possible",
                        "%{count} points possible",
                        p as i64,
                        &[],
                    )
                } else {
                    crate::i18n::t(
                        locale,
                        "rubrics.index.points_possible.other",
                        "%{count} points possible",
                        &[("count", &value)],
                    )
                };
                escape_html(&label)
            });
            let title_vars = [("title", r.title.as_deref().unwrap_or_default())];
            let edit_label = escape_html(&crate::i18n::t_inferred(locale, "Edit Rubric: %{title}", &title_vars));
            let delete_label = escape_html(&crate::i18n::t_inferred(locale, "Delete Rubric: %{title}", &title_vars));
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
                    "        <a href=\"{ctx_prefix}/rubrics/{}#edit\" class=\"hide-till-hover\" title=\"{edit_label}\" aria-label=\"{edit_label}\"><i class=\"icon-edit standalone-icon\"></i></a>\n",
                    r.id,
                );
            }
            if can_manage_rubrics {
                let _ = write!(
                    content,
                    "        <a href=\"{ctx_prefix}/rubrics/{}\" class=\"delete_rubric_link hide-till-hover\" title=\"{delete_label}\" aria-label=\"{delete_label}\"><i class=\"icon-end standalone-icon\"></i></a>\n",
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
        render_find_outcome_partial(&shell.locale, &mut content, &ctx_prefix);
        render_legacy_rubric_partial(
            &shell.locale,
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
        content.push_str(&rubric_criterion_dialog(&shell.locale));

        Ok(Page {
            title: Some(crumb.clone()),
            js_bundles: vec!["edit_rubric", "rubrics_index"],
            css_bundles: vec!["learning_outcomes", "proficiency_table", "side_tabs_table"],
            env,
            crumbs: vec![Crumb::text(crumb)],
            active_tab: Some("rubrics".into()),
            context_in_env: true,
            content,
            right_side,
            ..Page::default()
        })
    }
}

/// `t(key, "%{points} pts", points: html)`: the translation escaped, with
/// the html_safe `html` in place of `%{points}`.
fn span_points(locale: &str, key: &str, html: &str) -> String {
    escape_html(&crate::i18n::t(locale, key, "%{points} pts", &[("points", "\u{E000}")])).replace('\u{E000}', html)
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
    prefix: &str,
    outcome_id: i64,
    result: Option<&db::LearningOutcomeResultRow>,
    show_results_link: bool,
    attempt: Option<i64>,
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
    let attempt_str = attempt.unwrap_or(1);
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
            .unwrap_or_else(|| "%7B%7B%20id%20%7D%7D".to_string());
        let _ = writeln!(
            out,
            "    <a href=\"{prefix}/outcomes/{outcome_id}/results/{rid}\" class=\"title\">\n    {title_html}\n    </a>"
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
            .unwrap_or_else(|| "%7B%7B%20user_id%20%7D%7D".to_string());
        let _ = writeln!(
            out,
            "    <div class=\"results_link\">\n      <a href=\"{prefix}/outcomes/users/{uid}\">all outcome results for this student</a>\n    </div>"
        );
    }
    out.push_str("</li>\n");
    out
}

fn render_outcome_alignment_li(
    prefix: &str,
    outcome_id: i64,
    alignment: Option<&writes::OutcomeAlignmentDetailRow>,
) -> String {
    match alignment {
        None => {
            let url = format!("{prefix}/outcomes/{outcome_id}/alignments/%7B%7B%20id%20%7D%7D");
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
                .unwrap_or_else(|| format!("{prefix}"));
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
            let mut ct_class_html = escape_html(ct_class);
            if ct == "Assignment" {
                ct_class_html.push_str(" also_assignment");
            }
            let ct_lower_html = escape_html(&ct_lower);
            let url_html = escape_html(&url);
            format!(
                "<li id=\"alignment_{id}\" class=\"alignment {ct_class_html}\" data-id=\"{id}\"{has_ra} data-url=\"{url_html}\">\n  <div class=\"header\">\n    <a class=\"title icon-{ct_lower_html}\" href=\"{url_html}\">{title}</a>\n  </div>\n  <div class=\"links\"></div>\n  <div class=\"clear\"></div>\n</li>\n",
                id = al.id,
            )
        }
    }
}

pub(super) async fn outcome_show_body(
    req: &Req,
    outcome_id: i64,
    kind: &str,
    context_id: i64,
    prefix: &str,
    codes: Option<&[String]>,
) -> Result<(String, String), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let current = req
        .params
        .get("page")
        .unwrap_or("1")
        .parse::<i32>()
        .ok()
        .filter(|p| *p > 0)
        .ok_or(Fallback::INVALID_PAGE)? as i64;
    let alignments = writes::outcome_active_alignments_for_context(pool, outcome_id, kind, context_id).await?;
    let (results, total_pages) =
        writes::outcome_artifacts(pool, outcome_id, codes, req.params.get("sort"), current).await?;
    let right_side = format!(
        "<a class=\"btn button-sidebar-wide\" href=\"{prefix}/outcomes\">\n    <i class=\"icon-arrow-left\"></i>\n    Back to Outcomes\n  </a>\n"
    );

    let mut content = String::new();
    content.push_str("<h2>Aligned Items</h2>\n");
    if alignments.is_empty() {
        content.push_str("No aligned items\n");
    }
    content.push_str("<ul id=\"alignments\" class=\"orderable\">\n");
    for al in &alignments {
        content.push_str(&render_outcome_alignment_li(prefix, outcome_id, Some(al)));
    }
    content.push_str("</ul>\n<h2 style=\"margin-top: 20px;\">Outcome Artifacts</h2>\n");
    if results.is_empty() {
        content.push_str("No artifacts\n");
    }
    content.push_str("<div id=\"outcome_results\">\n  <ul id=\"outcome_results_list\">\n");
    for artifact in &results {
        let r = &artifact.result;
        if let Some(at) = r.artifact_type.as_deref() {
            if !at.is_empty() && at != "Submission" {
                content.push_str(&render_outcome_result_li(
                    prefix,
                    outcome_id,
                    Some(r),
                    true,
                    artifact.attempt,
                ));
            }
        }
    }
    content.push_str("  </ul>\n");
    if total_pages > 1 {
        let query = req.params.to_query(&["context_id", "context_type", "page"]);
        let mut params = form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect::<Vec<_>>();
        params.push(("context_id".into(), context_id.to_string()));
        params.push(("context_type".into(), kind.to_string()));
        content.push_str(&crate::routes::assignments::will_paginate(
            current,
            total_pages,
            false,
            |page| {
                let mut params = params.clone();
                params.push(("page".into(), page.to_string()));
                params.sort_by(|a, b| a.0.cmp(&b.0));
                let query = form_urlencoded::Serializer::new(String::new())
                    .extend_pairs(params)
                    .finish();
                escape_html(&format!("{}?{query}", req.path))
            },
        ));
    }
    content.push_str("\n</div>\n<div style=\"display: none;\">\n  <div id=\"outcome_results_total_pages\">");
    let _ = write!(content, "{total_pages}");
    let _ = writeln!(
        content,
        "</div>\n  <a href=\"{prefix}/outcomes/{}/results\" style=\"display: none;\" class=\"outcome_results_url\">&nbsp;</a>\n  <ul>",
        outcome_id
    );
    content.push_str(&render_outcome_result_li(prefix, outcome_id, None, true, None));
    content.push_str(&render_outcome_alignment_li(prefix, outcome_id, None));
    content.push_str("  </ul>\n</div>\n");

    Ok((content, right_side))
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
    let (content, right_side) = match outcome_show_body(
        &req,
        outcome.id,
        "Course",
        course_id,
        &format!("/courses/{course_id}"),
        Some(&[format!("course_{course_id}")]),
    )
    .await
    {
        Ok(body) => body,
        Err(e) if e.0 == Fallback::INVALID_PAGE.0 => {
            let page = ctx.page(Page {
                env,
                active_tab: Some("outcomes".into()),
                ..Page::default()
            });
            return page::error_pages::not_found_in_context(&req, &shell, &headers, page).await;
        }
        Err(e) => return Err(e),
    };
    let root = ctx.course.root_account_id;
    env.insert("PERMISSIONS".into(), json!({ "manage_outcomes": true }));
    let page_spec = ctx.page(Page {
        title: Some(outcome.short_description.clone()),
        js_bundles: vec!["outcome_alignment_v2"],
        css_bundles: vec!["learning_outcomes"],
        env,
        crumbs: vec![
            Crumb::link("Outcomes", format!("/courses/{course_id}/outcomes")),
            Crumb::link(
                outcome.short_description.clone(),
                format!("/courses/{course_id}/outcomes/{}", outcome.id),
            ),
        ],
        active_tab: Some("outcomes".into()),
        context_in_env: true,
        content,
        right_side: Some(right_side),
        ..Page::default()
    });
    let res = page::render(&req, &shell, page_spec).await?;
    let membership = canvas_db::modules_rows::user_course_membership_type(pool, course_id, shell.user.id)
        .await
        .map_err(Fallback::after_write)?;
    canvas_db::courses_rows::log_course_asset_access(
        pool,
        shell.user.id,
        course_id,
        root,
        &format!("learning_outcome_{}", outcome.id),
        "outcomes",
        "outcomes",
        membership.as_deref(),
        Some(&outcome.short_description),
        req.ctx.clock.now_naive(),
    )
    .await
    .map_err(Fallback::after_write)?;
    Ok(res)
}

fn rubric_criterion_dialog(locale: &str) -> String {
    let label_please_include_a_rating_title =
        escape_html(&crate::i18n::t_inferred(locale, "Please include a rating title", &[]));
    let label_please_include_a_description =
        escape_html(&crate::i18n::t_inferred(locale, "Please include a description", &[]));
    let label_additional_comments = escape_html(&crate::i18n::before_label(
        locale,
        &crate::i18n::t(locale, "shared.rubric_criterion_dialog.labels.additional_comments", "Additional Comments", &[]),
    ));
    let label_rating_description = escape_html(&crate::i18n::t_inferred(locale, "Rating Description", &[]));
    let label_long_description = escape_html(&crate::i18n::t_inferred(locale, "Long Description", &[]));
    let label_update_criterion = escape_html(&crate::i18n::t_inferred(locale, "Update Criterion", &[]));
    let label_rating_max_score = escape_html(&crate::i18n::t_inferred(locale, "Rating max score", &[]));
    let label_rating_min_score = escape_html(&crate::i18n::t_inferred(locale, "Rating min score", &[]));
    let label_update_comments = escape_html(&crate::i18n::t_inferred(locale, "Update Comments", &[]));
    let label_update_rating = escape_html(&crate::i18n::t_inferred(locale, "Update Rating", &[]));
    let label_rating_score = escape_html(&crate::i18n::t_inferred(locale, "Rating Score", &[]));
    let label_rating_title = escape_html(&crate::i18n::t_inferred(locale, "Rating Title", &[]));
    let label_description = escape_html(&crate::i18n::t_inferred(locale, "Description", &[]));
    let label_cancel = escape_html(&crate::i18n::t_inferred(locale, "Cancel", &[]));
    let range_to = escape_html(&crate::i18n::t_inferred(locale, "to", &[]));
    let minimum = escape_html(&crate::i18n::t_inferred(locale, "min", &[]));
    let pts_label = escape_html(&crate::i18n::t_inferred(locale, "pts", &[]));
    format!(
        r#"<div id="rubric_long_description_dialog" style="display: none;">
  <div class="editing">
    <form id="edit_criterion_form" class="no-margin-bottom">
      <div>
        <label class="rating_form_label">{label_description}
          <textarea class="description" rows="1" name="description"></textarea>
        </label>
        <i class="icon-warning icon-Solid description_error_message" aria-hidden="true" style="color: red; display: none">{label_please_include_a_description}</i>
      </div>
      <div>
        <label class="rating_form_label">{label_long_description}
          <textarea class="long_description" rows="4" name="long_description"></textarea>
        </label>
      </div>
      <div class="button-container">
        <button type="button" class="btn btn button-secondary cancel_button">{label_cancel}</button>
        <button type="button" class="btn save_button btn-primary">{label_update_criterion}</button>
      </div>
    </form>
  </div>
  <div class="displaying"><div class="long_description"></div></div>
</div>
<div id="rubric_criterion_comments_dialog" style="display: none;">
  <div class="criterion_description" style="border-bottom: 1px solid #ccc; padding: 5px 0; font-size: 1.2em; font-weight: bold; margin-bottom: 5px;" tabindex="-1"></div>
  <div class="editing">
    <label for="criterion_comments_textarea">{label_additional_comments}</label>
    <textarea id="criterion_comments_textarea" class="criterion_comments" name="criterion_comments" style="width: 370px;"></textarea>
    <div class="button-container">
      <button type="button" class="btn btn button-secondary cancel_button">{label_cancel}</button>
      <button type="button" class="btn save_button">{label_update_comments}</button>
    </div>
  </div>
  <div class="displaying">{label_additional_comments}<div class="criterion_comments" style="margin-top: 10px;"></div></div>
</div>
<div id="rubric_rating_dialog" style="display: none;">
  <div class="description" style="border-bottom: 1px solid #ccc; padding: 5px 0; font-size: 1.2em; font-weight: bold; margin-bottom: 5px;">
    <span id="edit_rating_form_criterion_description"></span>
  </div>
  <div class="editing">
    <form id="edit_rating_form" class="no-margin-bottom">
      <div class="toggle_for_hide_points">
        <div><label id='rating_form_score_label' class="rating_form_label">{label_rating_score}</label></div>
        <span id='rating_form_max_score_label' hidden>{label_rating_max_score}</span>
        <input id="points" aria-labelledby="rating_form_score_label" type="text" size="2" name="points" class="no-margin-bottom span1" />
        <span class="range_rating">{range_to} > <input aria-label="{label_rating_min_score}" type="text" size="2" name="min_points" class="no-margin-bottom span1 min_points" placeholder="{minimum}"/></span>{pts_label}
      </div>
      <div>
        <label for="rating_form_title" class="rating_form_label">{label_rating_title}</label>
        <input id="rating_form_title" type="text" class="rating_description" style="width: 90%;" name="description"/>
        <i class="icon-warning icon-Solid description_error_message" aria-hidden="true" style="color: red; display: none">{label_please_include_a_rating_title}</i>
      </div>
      <div>
        <label for="rating_form_description" class="rating_form_label">{label_rating_description}</label>
        <textarea id="rating_form_description" rows="4" style="width: 90%;" class="rating_long_description" name="rating_long_description" form="edit_rating_form"></textarea>
      </div>
      <div class="button-container">
        <button type="button" class="btn button-secondary cancel_button">{label_cancel}</button>
        <button type="button" class="btn btn-primary save_button ok_button">{label_update_rating}</button>
      </div>
    </form>
  </div>
</div>
"#
    )
}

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
                content.push_str(&render_outcome_result_li(
                    &format!("/courses/{course_id}"),
                    o.id,
                    Some(r),
                    false,
                    None,
                ));
            }
            content.push_str("          </ul>\n        </td>\n      </tr>\n");
        }
    }
    content.push_str("  </tbody>\n</table>\n");
    content.push_str(&rubric_criterion_dialog(&shell.locale));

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
