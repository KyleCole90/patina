//! HTML pages for route group `grading-config`:
//! - `GradingStandardsController#index` (account & course HTML)
//! - `AccountGradingSettingsController#index` (account HTML)

use crate::page::error_pages::ErrorAt;
use axum::response::Response;
use canvas_db::grading_config_rows as rows;
use canvas_flags::{Env as FlagEnv, Target};
use serde_json::{Map, Value, json};

use super::context::Which;
use super::standards::DEFAULT_SCHEME;
use crate::api::Fallback;
use crate::page::{self, AccountShell, CourseShell, Crumb, Page, Req, Shell};

/// `require_context`'s `api_find(Course.active | Account.active, ..)`: its
/// `RecordNotFound` is the 404 page.
async fn context_id(req: &Req, which: Which, raw: &str) -> Result<i64, Fallback> {
    // page routes only: a dot is Rails' routing 404
    crate::api::format::segment(raw)?;
    // logged out, Rails redirects to the login page before the lookup
    if req.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let id = match which {
        Which::Course => crate::api::find::course_id_in(&req.ctx, raw).await?,
        Which::Account => crate::api::find::account_id(&req.ctx, raw).await?,
    };
    id.ok_or(Fallback::NOT_FOUND)
}

fn default_scheme_pairs() -> Value {
    Value::Array(DEFAULT_SCHEME.iter().map(|(n, v)| json!([n, v])).collect())
}

/// `GET /accounts/:account_id/grading_standards` (HTML).
pub async fn account_grading_standards(mut req: Req, account: String) -> Result<Response, Fallback> {
    let account = context_id(&req, Which::Account, &account).await?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, account, &["manage_grading_schemes"]).await?;
    if !ctx.can("manage_grading_schemes") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account, Some("grading_standards"))));
    }
    let base = &shell.base_url;
    // `@context.root_account`
    let root = ctx.account.root_account_id.filter(|&r| r != 0).unwrap_or(account);
    let mut env = Map::new();
    env.insert("GRADING_STANDARDS_URL".into(), json!(format!("/accounts/{account}/grading_standards")));
    env.insert("GRADING_PERIOD_SETS_URL".into(), json!(format!("{base}/api/v1/accounts/{account}/grading_period_sets")));
    env.insert("ENROLLMENT_TERMS_URL".into(), json!(format!("{base}/api/v1/accounts/{root}/terms")));
    env.insert("HAS_GRADING_PERIODS".into(), json!(false));
    env.insert("DEFAULT_GRADING_STANDARD_DATA".into(), default_scheme_pairs());
    env.insert("CONTEXT_SETTINGS_URL".into(), json!(format!("/accounts/{account}/settings")));
    env.insert(
        "GRADING_PERIODS_UPDATE_URL".into(),
        json!(format!("{base}/api/v1/grading_period_sets/%7B%7B%20set_id%20%7D%7D/grading_periods/batch_update")),
    );
    env.insert("GRADING_PERIODS_READ_ONLY".into(), json!(root != account));
    env.insert(
        "GRADING_PERIOD_SET_UPDATE_URL".into(),
        json!(format!("{base}/api/v1/accounts/{account}/grading_period_sets/%7B%7B%20id%20%7D%7D")),
    );
    env.insert(
        "DELETE_GRADING_PERIOD_URL".into(),
        json!(format!("{base}/api/v1/accounts/{account}/grading_periods/%7B%7B%20id%20%7D%7D")),
    );
    let l = shell.locale.as_str();
    let page = ctx.page(Page {
        title: Some(crate::i18n::t(l, "grading_standards.account_index.title", "Grading Standards", &[])),
        css_bundles: vec!["grading_standards", "grading_period_sets", "enrollment_terms"],
        env,
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.grading_standards", "Grading", &[]),
            format!("/accounts/{account}/grading_standards"),
        )],
        active_tab: Some("grading_standards".into()),
        content: r#"<div id="react_grading_tabs"></div>"#.into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `GET /courses/:course_id/grading_standards` (HTML).
pub async fn course_grading_standards(mut req: Req, course: String) -> Result<Response, Fallback> {
    let course_id = context_id(&req, Which::Course, &course).await?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, &["manage_grading_schemes"]).await?;
    if !ctx.can("manage_grading_schemes") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Course", course_id, Some("grading_standards"))));
    }
    let pool = req.ctx.app.db.default_pool();
    let row = rows::course(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let has_own_group = rows::course_has_active_group(pool, course_id).await?;
    let (has_periods, weighted) = if has_own_group {
        (true, false)
    } else {
        match rows::term_active_group(pool, row.enrollment_term_id).await? {
            Some(g) => (true, g.weighted == Some(true)),
            None => (false, false),
        }
    };
    let base = &shell.base_url;
    let mut env = Map::new();
    env.insert("GRADING_STANDARDS_URL".into(), json!(format!("/courses/{course_id}/grading_standards")));
    env.insert("GRADING_PERIOD_SETS_URL".into(), json!(format!("{base}/api/v1/accounts/{course_id}/grading_period_sets")));
    env.insert("ENROLLMENT_TERMS_URL".into(), json!(format!("{base}/api/v1/accounts/{course_id}/terms")));
    env.insert("HAS_GRADING_PERIODS".into(), json!(has_periods));
    env.insert("DEFAULT_GRADING_STANDARD_DATA".into(), default_scheme_pairs());
    env.insert("CONTEXT_SETTINGS_URL".into(), json!(format!("/courses/{course_id}/settings")));
    env.insert("GRADING_PERIODS_URL".into(), json!(format!("{base}/api/v1/courses/{course_id}/grading_periods")));
    env.insert("GRADING_PERIODS_WEIGHTED".into(), json!(weighted));
    let l = shell.locale.as_str();
    let page = ctx.page(Page {
        title: Some(crate::i18n::t(l, "grading_standards.course_index.title", "Grading Standards", &[])),
        js_bundles: vec!["course_grading_standards"],
        css_bundles: vec!["grading_standards", "grading_periods"],
        env,
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.grading_standards", "Grading", &[]),
            format!("/courses/{course_id}/grading_standards"),
        )],
        active_tab: Some("grading_standards".into()),
        content: r#"<div id="react_grading_tabs"></div>"#.into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

/// `GET /accounts/:account_id/grading_settings(/*path)` (HTML).
pub async fn account_grading_settings(mut req: Req, account: String) -> Result<Response, Fallback> {
    let account = context_id(&req, Which::Account, &account).await?;
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let ctx = AccountShell::load(&req, &shell, account, &["read_as_admin"]).await?;
    if !ctx.can("read_as_admin") {
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account, Some("grading_standards"))));
    }
    let fenv = FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let sa = Target::account(&fenv, shell.site_admin).await?;
    let custom_statuses = fenv.feature_enabled(&sa, "custom_gradebook_statuses").await?;
    let archived = fenv.feature_enabled(&sa, "archived_grading_schemes").await?;
    let default_acct = fenv.feature_enabled(&sa, "default_account_grading_scheme").await?;
    let mut env = Map::new();
    env.insert("CUSTOM_GRADEBOOK_STATUSES_ENABLED".into(), json!(custom_statuses));
    env.insert("ARCHIVED_GRADING_SCHEMES_ENABLED".into(), json!(archived));
    let root = ctx.account.root_account_id.filter(|&r| r != 0).unwrap_or(account);
    env.insert("IS_ROOT_ACCOUNT".into(), json!(root == account));
    env.insert("ROOT_ACCOUNT_ID".into(), json!(root.to_string()));
    env.insert("DEFAULT_ACCOUNT_GRADING_SCHEME_ENABLED".into(), json!(default_acct));
    let l = shell.locale.as_str();
    let page = ctx.page(Page {
        title: None,
        css_bundles: vec!["grading_period_sets", "enrollment_terms"],
        env,
        crumbs: vec![Crumb::link(
            crate::i18n::t(l, "crumbs.grading_settings", "Grading", &[]),
            format!("/accounts/{account}/grading_settings"),
        )],
        active_tab: Some("grading_standards".into()),
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}
