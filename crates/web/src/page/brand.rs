//! `active_brand_config`, `effective_brand_config` and BrandConfig's parent
//! chain. The compiled URL and serialized row belong to the selected theme.
//! Only variable lookup and override assets walk the theme's parents.

use std::collections::HashSet;

use canvas_db::accounts_ext_rows as xdb;
use canvas_policy::facts::Settings;
use serde_json::{Map, Value};

use crate::api::{Fallback, raised};
use crate::ctx::Ctx;

#[derive(Clone, Debug)]
pub struct ActiveBrand {
    pub md5: String,
    pub variables: Map<String, Value>,
    pub json: Value,
}

impl ActiveBrand {
    pub fn url(&self, kind: &str, default_md5: &str) -> String {
        format!("/dist/brandable_css/{}/variables-{default_md5}.{kind}", self.md5)
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.variables.get(name).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
    }
}

#[derive(Default)]
pub struct Overrides {
    pub css: Vec<String>,
    pub js: Vec<String>,
}

#[derive(Default)]
pub struct Theme {
    pub active: Option<ActiveBrand>,
    pub overrides: Overrides,
}

/// `Context.get_account(@context)` or, on a page without one, the
/// lowest account containing all of the current user's enrollments.
pub(crate) async fn viewer_account(ctx: &Ctx) -> Result<i64, Fallback> {
    let root = ctx.domain_root_account.id;
    match &ctx.login {
        None => Ok(root),
        Some(login) => super::shell::resolve_brand_account(ctx.app.db.default_pool(), login.user.id, root).await,
    }
}

pub(crate) async fn resolve(
    ctx: &Ctx,
    account_id: i64,
    site_admin: i64,
    high_contrast: bool,
    k12: bool,
) -> Result<Theme, Fallback> {
    let pool = ctx.app.db.default_pool();
    if !k12 && !canvas_db::accounts::any_brand_config(pool).await?
        && ctx.session.as_ref().is_none_or(|s| s.brand_config.is_none())
    {
        return Ok(Theme::default());
    }
    let root = canvas_db::accounts::layout(pool, ctx.domain_root_account.id).await?.ok_or(Fallback::NOT_FOUND)?;
    let settings = Settings::parse(root.settings.as_deref());
    let site = xdb::account_brand_md5(pool, site_admin).await?;
    let md5 = match ctx.session.as_ref().and_then(|s| s.brand_config.as_ref()) {
        Some(preview) => preview.clone(),
        None => {
            let chain = canvas_db::page_env_store::account_chain_settings(pool, account_id).await?;
            let subaccounts = chain.first().is_some_and(|a| Settings::parse(a.settings.as_deref()).truthy("sub_account_includes"));
            let mut selected = None;
            for account in chain.iter().rev().filter(|a| subaccounts || a.parent_account_id.is_none()) {
                selected = xdb::account_brand_md5(pool, account.id).await?;
                if selected.is_some() {
                    break;
                }
            }
            selected.or_else(|| site.clone())
        }
    };
    let mut theme = load(pool, md5).await?;
    // active_brand_config selects BrandConfig.k12_config even for a
    // blank theme-editor preview. LoadInitialData installs this theme.
    if theme.active.is_none() && k12 {
        theme = load(pool, Some(MD5_OF_K12_CONFIG.to_string())).await?;
        if theme.active.is_none() {
            return Err(Fallback::NOT_FOUND);
        }
    }
    // include_account_css/js explicitly ignore the high-contrast preference.
    // Pseudonym#works_for_account? is unconditional in OSS.
    if !settings.truthy("global_includes") || theme.active.is_none() {
        theme.overrides = load(pool, site).await?.overrides;
    }
    if high_contrast {
        theme.active = None;
    }
    Ok(theme)
}

const MD5_OF_K12_CONFIG: &str = "a1f113321fa024e7a14cb0948597a2a4";

/// `BrandConfig.k12_config`, which uses `find`: a missing row is a 404.
pub(crate) async fn k12(pool: &canvas_db::PgPool) -> Result<ActiveBrand, Fallback> {
    load(pool, Some(MD5_OF_K12_CONFIG.to_string())).await?.active.ok_or(Fallback::NOT_FOUND)
}

async fn load(pool: &canvas_db::PgPool, mut md5: Option<String>) -> Result<Theme, Fallback> {
    let mut theme = Theme::default();
    let mut seen = HashSet::new();
    while let Some(key) = md5 {
        if !seen.insert(key.clone()) {
            return Err(Fallback::TEMPLATE_ERROR);
        }
        let Some(raw) = xdb::brand_config_json(pool, &key).await? else { break };
        let mut row: Map<String, Value> = serde_json::from_str(&raw).map_err(|_| Fallback::TEMPLATE_ERROR)?;
        md5 = row.get("parent_md5").and_then(Value::as_str)
            .map(|v| v.rsplit('~').next().unwrap_or(v).to_string());
        for (column, urls) in [("css_overrides", &mut theme.overrides.css), ("js_overrides", &mut theme.overrides.js)] {
            if let Some(url) = row.get(column).and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                urls.push(url.to_owned());
            }
        }
        let variables = match row.get("variables").and_then(Value::as_str).filter(|v| !v.trim().is_empty()) {
            None => Map::new(),
            Some(raw) => match raised::yaml_json(&raised::yaml(raw)?)? {
                Value::Object(map) => map,
                Value::Null => Map::new(),
                _ => return Err(Fallback::TEMPLATE_ERROR),
            },
        };
        if let Some(active) = &mut theme.active {
            for (name, value) in variables {
                active.variables.entry(name).or_insert(value);
            }
        } else {
            row.insert("variables".into(), Value::Object(variables.clone()));
            for k in ["created_at", "updated_at"] {
                if let Some(Value::String(s)) = row.get_mut(k) && let Some(seconds) = s.get(..19) {
                    *s = format!("{seconds}Z");
                }
            }
            theme.active = Some(ActiveBrand { md5: key, variables, json: Value::Object(row) });
        }
    }
    // `css_and_js_overrides` prepends each ancestor's assets.
    theme.overrides.css.reverse();
    theme.overrides.js.reverse();
    Ok(theme)
}
