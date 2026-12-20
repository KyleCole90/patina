//! Renders `layouts/application.html.erb` around a [`Page`]: the head with
//! its bundles and globals, the global nav, crumbs, section tabs, content,
//! and the foot, plus the response headers Rails sends with a page.

use std::sync::OnceLock;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use minijinja::{Environment, Value as Tpl, context};
use serde_json::{Value, json};
use sha2::Sha512;

use super::env::{self, Inputs};
use super::nav;
use super::context::user_top_navigation_tools;
use super::shell::{Owner, Shell};
use super::{Page, Req, assets};
use crate::api::Fallback;

fn templates() -> &'static Environment<'static> {
    static ENV: OnceLock<Environment<'static>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut e = Environment::new();
        // ERB escaping: `& < > " '`, never `/` (minijinja writes `&#x2f;`).
        e.set_formatter(|out, state, value| {
            match value.as_str() {
                Some(s) if matches!(state.auto_escape(), minijinja::AutoEscape::Html) && !value.is_safe() => {
                    out.write_str(&crate::redirect::html_escape(s))?;
                    Ok(())
                }
                _ => minijinja::escape_formatter(out, state, value),
            }
        });
        e.add_function("t", template_t);
        e.add_template("layout.html", include_str!("templates/layout.html")).expect("layout template");
        e.add_template("borderless_lti.html", include_str!("templates/borderless_lti.html"))
            .expect("borderless_lti template");
        e.add_template("in_rce_lti.html", include_str!("templates/in_rce_lti.html"))
            .expect("in_rce_lti template");
        e.add_template("mobile_embed.html", include_str!("templates/mobile_embed.html"))
            .expect("mobile_embed template");
        e.add_template("bare.html", include_str!("templates/bare.html"))
            .expect("bare template");
        e.add_template("styleguide.html", include_str!("templates/styleguide.html"))
            .expect("styleguide template");
        e.add_template("static_notices.html", include_str!("templates/static_notices.html"))
            .expect("static notices template");
        e.add_template("nav_header.html", include_str!("templates/nav_header.html"))
            .expect("nav header template");
        e.add_template("microfrontend_override_indicator.html", include_str!("templates/microfrontend_override_indicator.html"))
            .expect("microfrontend override indicator template");
        e
    })
}

/// `t(default, key=..., wrapper=..., **vars)` in a template: the
/// translation in the render's `locale`, by `key` (absolute) or the key
/// i18nliner infers from `default`. With `wrapper`, the escaped text's
/// `*runs*` become the wrapper's HTML (`\\1` is the run) and the result is
/// safe HTML.
pub fn template_t(state: &minijinja::State, default: String, kwargs: minijinja::value::Kwargs) -> Result<Tpl, minijinja::Error> {
    let locale = state.lookup("locale").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| "en".into());
    let key: Option<String> = kwargs.get("key")?;
    let wrapper: Option<String> = kwargs.get("wrapper")?;
    let mut vars = Vec::new();
    for name in kwargs.args() {
        if name != "key" && name != "wrapper" {
            let v: Tpl = kwargs.get(name)?;
            vars.push((name.to_string(), v.to_string()));
        }
    }
    kwargs.assert_all_used()?;
    let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    if let Some(w) = wrapper {
        let html = crate::i18n::t_wrapped(&locale, key.as_deref().unwrap_or(""), &default, &vars, &[&w]);
        return Ok(Tpl::from_safe_string(html));
    }
    Ok(Tpl::from(match key {
        Some(k) => crate::i18n::t(&locale, &k, &default, &vars),
        None => crate::i18n::t_inferred(&locale, &default, &vars),
    }))
}

/// `before_label(key, default)` in a template: the label's translation
/// through `#before_label_wrapper` ("%{text}:").
pub fn template_label(state: &minijinja::State, default: String, kwargs: minijinja::value::Kwargs) -> Result<Tpl, minijinja::Error> {
    let locale = state.lookup("locale").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| "en".into());
    let key: String = kwargs.get("key")?;
    kwargs.assert_all_used()?;
    Ok(Tpl::from(crate::i18n::before_label(&locale, &crate::i18n::t(&locale, &key, &default, &[]))))
}

/// `t(key, default, var: html_safe)` in a template: the escaped translation
/// with each (already safe) HTML var put in as is. Without `key`, the key
/// i18nliner infers from `default`; `wrapper`/`wrapper2` wrap `*`/`**` runs.
pub fn template_t_html(state: &minijinja::State, default: String, kwargs: minijinja::value::Kwargs) -> Result<Tpl, minijinja::Error> {
    let locale = state.lookup("locale").and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| "en".into());
    let key: Option<String> = kwargs.get("key")?;
    let key = key.or_else(|| crate::i18n::inferred_key(&default)).unwrap_or_default();
    let wrappers: Vec<String> = ["wrapper", "wrapper2"]
        .iter()
        .map(|n| kwargs.get::<Option<String>>(n))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect();
    let mut html = Vec::new();
    for name in kwargs.args() {
        if !matches!(name, "key" | "wrapper" | "wrapper2") {
            let v: String = kwargs.get(name)?;
            html.push((name.to_string(), v));
        }
    }
    kwargs.assert_all_used()?;
    let marks: Vec<(String, String)> = html.iter().enumerate().map(|(i, (n, _))| (n.clone(), format!("\u{1}{i}\u{1}"))).collect();
    let vars: Vec<(&str, &str)> = marks.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let escaped = crate::redirect::html_escape(&crate::i18n::t(&locale, &key, &default, &vars));
    let wrappers: Vec<&str> = wrappers.iter().map(String::as_str).collect();
    let mut out = crate::i18n::wrap(&escaped, &wrappers);
    for (i, (_, v)) in html.iter().enumerate() {
        out = out.replace(&format!("\u{1}{i}\u{1}"), v);
    }
    Ok(Tpl::from_safe_string(out))
}

macro_rules! svg {
    ($file:literal) => {
        Tpl::from_safe_string(
            include_str!(concat!("../../../../../app/views/shared/svg/", $file)).to_string(),
        )
    };
}

/// `GlobalNavigationHelper#svg_icon` tries the K-12 partial first,
/// then the standard one. Only named application assets can be inlined.
pub fn help_icon(name: &str, k12: bool) -> Option<&'static str> {
    macro_rules! icons {
        ($dir:literal, $($name:literal),*) => {
            match name {
                $($name => Some(include_str!(concat!("../../../../../app/views/shared/svg/", $dir, "_svg_icon_", $name, ".svg"))),)*
                _ => None,
            }
        };
    }
    if k12 {
        let icon = icons!("k12/", "calendar_new_styles", "courses", "courses_new_styles", "dashboard", "grades_new_styles", "inbox");
        if icon.is_some() {
            return icon;
        }
    }
    icons!("",
        "accounts_new_styles", "apple", "apps", "arrow_end", "arrow_right", "calendar", "calendar_new_styles",
        "canvas", "clever", "cog", "courses", "courses_new_styles", "dashboard", "facebook", "folder",
        "github", "google", "grades", "grades_new_styles", "groups_new_styles", "help", "history", "home",
        "inbox", "information", "lifepreserver", "linkedin", "magnify", "mail", "microsoft", "navtoggle",
        "passport"
    )
}

/// The nav icons, verbatim from `app/views/shared/svg`. `k12?` swaps in
/// the `k12/` partials for the icons `_new_nav_header` renders that way.
fn svgs(help_svg: &str, k12: bool) -> Tpl {
    let k = |name: &str| Tpl::from_safe_string(help_icon(name, k12).unwrap_or_default().to_owned());
    context! {
        accounts => svg!("_svg_icon_accounts_new_styles.svg"),
        login => svg!("_svg_login_new_styles.svg"),
        dashboard => k("dashboard"),
        home => svg!("_svg_icon_home.svg"),
        courses => k("courses_new_styles"),
        groups => svg!("_svg_icon_groups_new_styles.svg"),
        calendar => k("calendar_new_styles"),
        inbox => k("inbox"),
        arrow_end => svg!("_svg_icon_arrow_end.svg"),
        history => svg!("_svg_icon_history.svg"),
        help => Tpl::from_safe_string(help_svg.to_owned()),
        navtoggle => svg!("_svg_icon_navtoggle.svg"),
    }
}

/// The `widget_dashboard_overridable` and
/// `current_user_has_teacher_enrollment` keys `ApplicationController#js_env`
/// adds after `use_dyslexic_font`.
fn dashboard_env(shell: &Shell, mobile: bool) -> Result<Vec<(String, Value)>, Fallback> {
    use canvas_policy::facts::EnrollmentType as T;
    let mine = || shell.facts.enrollments.iter().filter(|e| e.user == shell.me());
    let state_not = |e: &&canvas_policy::facts::Enrollment, states: &[&str]| {
        !states.contains(&e.workflow_state.as_str())
    };
    let mut out = vec![];
    if shell.flag(Owner::Root, "widget_dashboard") {
        // widget_dashboard_eligible?
        let observer = mine().any(|e| {
            e.kind == T::Observer && state_not(&e, &["rejected", "completed", "deleted", "inactive"])
        });
        let non_student = mine().any(|e| {
            !matches!(e.kind, T::Student | T::StudentView | T::Observer)
                && state_not(&e, &["rejected", "inactive", "deleted", "completed"])
        });
        if observer || (!non_student && !shell.account_membership()) {
            // User#prefers_widget_dashboard? returns the explicit value verbatim.
            if !mobile {
                let pref = match shell.prefs.get("widget_dashboard_user_preference") {
                    None => json!(false),
                    Some(yaml_rust2::Yaml::Boolean(b)) => json!(b),
                    Some(_) => {
                        let prefs = crate::api::raised::yaml(shell.user.preferences.as_deref().unwrap_or(""))?;
                        prefs.get("widget_dashboard_user_preference")
                            .map(crate::api::raised::yaml_json).transpose()?.unwrap_or(json!(false))
                    }
                };
                out.push(("widget_dashboard_overridable".to_string(), pref));
            }
        }
    }
    if shell.flag(Owner::Root, "restrict_student_access") {
        let teacher = mine()
            .any(|e| e.kind == T::Teacher && state_not(&e, &["rejected", "inactive", "deleted"]));
        out.push(("current_user_has_teacher_enrollment".to_string(), json!(teacher)));
    }
    Ok(out)
}

/// The layout's refusals that depend only on the request and the shell.
/// Every [`Shell`] constructor runs this, so a handler meets them before its
/// first write and [`render`] never falls back on them after one.
pub async fn preflight(req: &Req, shell: &Shell) -> Result<(), Fallback> {
    let a = assets::get().map_err(Fallback)?;
    dashboard_env(shell, super::mobile_device(req))?;
    head_assets(req, shell, None, a)?;
    // a page with no context lists them
    if shell.lists_top_navigation_tools() {
        user_top_navigation_tools(req, shell).await?;
    }
    Ok(())
}

/// A page rendering just an asset string has no ContextEnv. Resolve
/// required permissions against that asset, just like the context shells.
async fn asset_nav_tools(req: &Req, shell: &Shell, asset: &str) -> Result<Vec<super::shell::GlobalNavTool>, Fallback> {
    use canvas_policy::Model;
    use canvas_policy::ids::{AccountId, CourseId, UserId};
    use canvas_policy::load::{Scope, load};
    use canvas_policy::enrollment_facts::CourseSection;
    let Some((kind, id)) = asset.rsplit_once('_').and_then(|(k, v)| Some((k, v.parse::<i64>().ok()?))) else {
        return Ok(shell.global_nav_for(|_| false));
    };
    let pool = req.ctx.app.db.default_pool();
    let me = shell.me();
    let mut scope = Scope {
        users: vec![me],
        accounts: vec![AccountId(shell.root.id), AccountId(shell.site_admin)],
        courses: vec![],
    };
    let mut section = None;
    match kind {
        "user" => scope.users.push(UserId(id)),
        "account" => scope.accounts.push(AccountId(id)),
        "course" => scope.courses.push(CourseId(id)),
        "course_section" => {
            if let Some(s) = canvas_db::enrollments_store::section_by_id(pool, id).await? {
                scope.courses.push(CourseId(s.course_id));
                section = Some(CourseSection { id, course: CourseId(s.course_id), workflow_state: s.workflow_state });
            }
        }
        _ => return Ok(shell.global_nav_for(|_| false)),
    }
    let facts = load(pool, &scope).await?;
    let env = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    Ok(crate::policy_flags::PolicyFlags::new(&req.ctx.app.flags).settle(&env, |flags| {
        let pol = canvas_policy::Policy::new(&facts, flags, req.ctx.clock.now_naive());
        shell.global_nav_for(|p| match kind {
            "user" => canvas_policy::facts::User::right(p).is_some_and(|r|
                facts.users.get(&UserId(id)).is_some_and(|u| pol.grants(u, Some(me), r))),
            "account" => canvas_policy::facts::Account::right(p).is_some_and(|r|
                facts.accounts.get(&AccountId(id)).is_some_and(|a| pol.grants(a, Some(me), r))),
            "course" => canvas_policy::facts::Course::right(p).is_some_and(|r|
                facts.courses.get(&CourseId(id)).is_some_and(|c| pol.grants(c, Some(me), r))),
            "course_section" => CourseSection::right(p).is_some_and(|r|
                section.as_ref().is_some_and(|s| facts.courses.contains_key(&s.course) && pol.grants(s, Some(me), r))),
            _ => false,
        })
    }).await?)
}

/// The global nav tools checked on the page's `@context`: its context
/// shell's, the viewer's, else the domain root's.
fn page_global_nav_tools<'a>(
    shell: &'a Shell,
    context: Option<&'a super::env::ContextEnv>,
    user_context: bool,
) -> &'a [super::shell::GlobalNavTool] {
    if let Some(tools) = context.and_then(|c| c.global_nav_tools.as_ref()) {
        return tools;
    }
    if user_context {
        if let Some(tools) = &shell.global_nav_user_tools {
            return tools;
        }
    }
    &shell.global_nav_tools
}

/// `@context` is the viewer: `user_current_context`, or the viewer's asset.
fn viewer_context(shell: &Shell, page: &Page) -> bool {
    page.user_current_context.is_some()
        || (page.context.is_none() && page.context_asset.as_deref() == Some(format!("user_{}", shell.user.id).as_str()))
}

/// `ENV.CONTEXT_TIMEZONE`'s script, for a context shell that sets it.
pub fn preflight_zone(_zone: &str) -> Result<(), Fallback> {
    let _ = assets::get().map_err(Fallback)?;
    Ok(())
}

async fn rce_auto_save_max_age_ms(pool: &canvas_db::PgPool) -> Result<i64, Fallback> {
    Ok(match canvas_db::settings::get(pool, "rce_auto_save_max_age_ms").await? {
        Some(v) => crate::api::paginate::ruby_to_i(&v),
        None => 86_400_000,
    })
}

pub fn defer_js_bundle(setting: &str, bundle: &str) -> bool {
    if setting.is_empty() {
        return false;
    }
    let items: Vec<&str> = setting.split(',').collect();
    items.contains(&bundle)
        || (items.contains(&"*") && !items.iter().any(|&s| s.strip_prefix('!') == Some(bundle)))
}

fn fonts(a: &assets::Assets) -> Vec<String> {
    ["Regular", "Bold", "Italic"]
        .iter()
        .map(|w| a.path_to_asset(&format!("fonts/lato/extended/Lato-{w}.woff2")))
        .collect()
}

/// `ActionView::Helpers::AssetTagHelper#favicon_link_tag` + `RevvedAssetUrls`.
fn image_asset_href(a: &assets::Assets, source: &str) -> String {
    if source.starts_with("//")
        || source.split_once("://").is_some_and(|(scheme, _)| {
            !scheme.is_empty()
                && scheme
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        })
    {
        return source.to_string();
    }
    if source.starts_with('/') {
        a.path_to_asset(source)
    } else {
        a.path_to_asset(&format!("images/{source}"))
    }
}

/// The stylesheets and icons every layout links.
fn head_assets(
    req: &Req, shell: &Shell, context: Option<&env::ContextEnv>, a: &assets::Assets,
) -> Result<(String, String, String, String), Fallback> {
    let variant = shell.css_variant(false);
    let fonts_css = a.css_url("fonts", &variant).map_err(Fallback)?;
    let common_css = a.css_url("common", &variant).map_err(Fallback)?;
    let apple_src = shell
        .brand_in(context)
        .and_then(|b| b.value("ic-brand-apple-touch-icon"))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("apple-touch-icon.png");
    let apple_touch_icon = image_asset_href(a, apple_src);
    let fav_custom = shell
        .brand_in(context)
        .and_then(|b| b.value("ic-brand-favicon"))
        .filter(|s| !s.trim().is_empty() && *s != "favicon.ico");
    let fav_src = fav_custom.unwrap_or(if req.ctx.app.test_mode { "favicon-yellow.ico" } else { "favicon.ico" });
    let favicon = image_asset_href(a, fav_src);
    Ok((fonts_css, common_css, apple_touch_icon, favicon))
}

pub async fn render(req: &Req, shell: &Shell, mut page: Page) -> Result<Response, Fallback> {
    // Rails looks up an HTML template for JS, without the HTML layout.
    // Quiz lookup runs in a before_action. Its rescued 404 uses the full
    // application layout even for a JS request.
    let quiz_rescue = page.force_html_format && page.active_tab.as_deref() == Some("quizzes");
    if super::page_suffix(&req.path) == Some("js") && !quiz_rescue {
        let mut res = axum::response::Html(page.content).into_response();
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
        return Ok(res);
    }
    // the bare layout is the borderless one inside `<body class="bare-layout">`
    let bare = page.bare;
    // the styleguide layout has no navigation either, but shows the notices
    let styleguide = page.styleguide;
    page.borderless_lti |= bare || styleguide;
    // only the application layout sets badge counts
    let badge_write = page.context.as_mut().and_then(|c| c.course.as_mut()).and_then(|c| c.badge_write.take());
    let badge_write = badge_write.filter(|_| !page.borderless_lti && !page.mobile_embed && !page.in_rce_lti);
    // write-safety: `preflight` refused these when the shell loaded
    let a = assets::get().map_err(Fallback)?;
    // write-safety: `preflight`
    let dashboard_env = dashboard_env(shell, super::mobile_device(req))?;
    let pool = req.ctx.app.db.default_pool();
    // `@context` is the page's. `set_page_view`'s page view: its id and update
    // url go in the page, and `users#user_dashboard` turns page views
    // off for pingdom after generating one.
    let media_context = page.context.as_ref().map(|c| c.asset_string.as_str()).or(page.context_asset.as_deref());
    let mut media_settings = None;
    if (media_context.is_some_and(|c| c.starts_with("course_") || c.starts_with("group_"))
        || req.path.ends_with("/file_preview") || req.path.starts_with("/conversations"))
        && let Some(config) = crate::routes::kaltura_config(pool).await?
    {
        media_settings = Some(Value::Object(config.public_settings()?));
    }
    let page_views_enabled = canvas_db::page_views::config(pool).await?.enabled;
    if let (Some(slot), Some(asset)) = (&req.ctx.page_view, &page.context_asset) {
        slot.set_context_asset(asset);
    }
    let pv_record = match &req.ctx.page_view {
        Some(slot) if page_views_enabled && req.ctx.page_view_request && !shell.anonymous => {
            let pingdom = req
                .ctx
                .login
                .as_ref()
                .and_then(|l| l.pseudonym.as_ref())
                .is_some_and(|p| p.unique_id == "pingdom@instructure.com");
            if pingdom && req.path == "/" {
                slot.disable();
            }
            slot.generated(&a.jwt_key)
        }
        _ => None,
    };
    // write-safety: `preflight`
    let rce_age = rce_auto_save_max_age_ms(pool).await?;
    let deferred_js_setting = canvas_db::settings::get(pool, "deferred_js_bundles")
        .await?
        .unwrap_or_default();
    let key = req.ctx.app.encryption_keys.current();
    let top_nav = shell.flag(Owner::Root, "top_navigation_placement");
    let immersive_reader = page.immersive_reader_page
        && (page.immersive_reader_context_root.unwrap_or_else(|| shell.flag(Owner::Root, "immersive_reader_wiki_pages"))
            || shell.flag(Owner::User, "user_immersive_reader_wiki_pages"));
    let tutorials_enabled =
        if !page.borderless_lti && !page.mobile_embed && !page.in_rce_lti && shell.flag(Owner::Root, "new_user_tutorial")
        {
        let fenv = canvas_flags::Env {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        super::env_helpers::user_show_new_user_tutorial(pool, &fenv, shell.user.id).await?
    } else {
        false
    };
    let tours = shell.flag(Owner::Root, "product_tours");
    let hc = shell.flag(Owner::User, "high_contrast");
    let variant = shell.css_variant(false);

    super::rce::apply_rcs_test_host(req, shell, page.context.as_ref(), &mut page.env).await?;
    let user_context = page.context.is_none()
        && (page.user_current_context.is_some() || page.env.contains_key("current_context"));
    // the global nav's `@context` is the viewer for a `user_<me>` asset too
    let viewer_nav = user_context || viewer_context(shell, &page);
    super::rce::insert_display_scopes(&mut page.env);
    if user_context && shell.lists_top_navigation_tools() {
        // write-safety: `preflight` listed them
        user_top_navigation_tools(req, shell).await?.insert(&mut page.env);
    }
    let asset_host = crate::cdn::asset_host(&req.scheme);
    let usage = match page.usage_metrics.take() {
        Some(usage) => *usage,
        None => env::UsageMetrics::load(req, page.initial_env_shell.as_deref().unwrap_or(shell)).await?,
    };
    let mut js_env = env::base(&Inputs {
        session_timezone: req.params.get("session_timezone"),
        shell: page.initial_env_shell.as_deref().unwrap_or(shell),
        assets: a,
        asset_host: asset_host.as_deref(),
        encryption_key: key,
        rails_env: if req.ctx.app.test_mode { "test" } else { "production" },
        rce_auto_save_max_age_ms: rce_age,
        context: if page.initial_env_shell.is_some() { None } else { page.context.as_ref() },
        user_context,
        top_nav_scopes: page.env.get("LTI_TOOL_SCOPES"),
        page_view_update_url: pv_record.as_ref().map(|(_, u)| u.as_str()),
        usage: &usage,
    })
    // write-safety: a page shape its handler always builds (not data)
    .map_err(Fallback)?;
    if let Some(cc) = page.user_current_context.take() {
        // a user answers `feature_enabled?`; an assessment question doesn't
        if cc["type"] == "User" {
            page.context_features.get_or_insert([false, false]);
        }
        js_env.insert("current_context".into(), cc);
    }
    if let Some(on) = page.context_features {
        for (k, v) in ["canvas_k6_theme", "lti_asset_processor_course"].into_iter().zip(on) {
            js_env["FEATURES"][k] = json!(v);
        }
    }
    let instui_topnav = page.instui_topnav && shell.flag(Owner::Root, "instui_nav");
    if instui_topnav && !page.env.contains_key("breadcrumbs") {
        page.snapshot_breadcrumbs();
    }
    let asset_tools;
    let nav_tools = if shell.global_nav_needs_root_context
        && !viewer_nav && page.context.is_none()
        && let Some(asset) = page.context_asset.as_deref()
        && asset != format!("account_{}", shell.root.id)
    {
        asset_tools = asset_nav_tools(req, shell, asset).await?;
        asset_tools.as_slice()
    } else {
        page_global_nav_tools(shell, page.context.as_ref(), viewer_nav)
    };
    if !dashboard_env.is_empty() {
        let after = if js_env.contains_key("use_dyslexic_font") { "use_dyslexic_font" } else { "RAILS_ENVIRONMENT" };
        let mut extra = Some(dashboard_env);
        let mut out = serde_json::Map::new();
        for (k, v) in std::mem::take(&mut js_env) {
            let here = k == after;
            out.insert(k, v);
            if here {
                out.extend(extra.take().into_iter().flatten());
            }
        }
        // `env::base` always puts RAILS_ENVIRONMENT, so `extra` went in above
        js_env = out;
    }
    if page.context_in_env {
        js_env.insert("context_asset_string".into(), json!(page.context_asset));
    }
    let math = js_env["FEATURES"]["new_math_equation_handling"].take();
    js_env["FEATURES"].as_object_mut().expect("FEATURES").shift_remove("new_math_equation_handling");
    // `js_env` writes a `TimeWithZone` in `Time.zone`; the page builders write UTC
    let zone = shell.zone()?;
    for (k, mut v) in page.env {
        if k != "VALID_DATE_RANGE" {
            super::env_helpers::localize_all_times(&mut v, &zone);
        }
        js_env.insert(k, v);
    }
    for (k, v) in page.extra_features {
        js_env["FEATURES"][k] = v;
    }
    js_env["FEATURES"]["new_math_equation_handling"] = if page.legacy_math { json!(false) } else { math };
    let course = page.context.as_ref().and_then(|c| c.course.as_ref());
    let group = page.context.as_ref().and_then(|c| c.group.as_ref());
    for (k, v) in course.iter().flat_map(|c| c.features.iter()) {
        js_env["FEATURES"][*k] = v.clone();
    }
    let show_notebook = page.action_features.iter().any(|(k, v)| *k == "notebook" && *v == true);
    for (k, v) in page.action_features {
        js_env["FEATURES"][k] = v;
    }
    let minimal_layout = page.borderless_lti || page.mobile_embed || page.in_rce_lti;
    if top_nav && !minimal_layout {
        js_env.insert("INIT_DRAWER_LAYOUT_MUTEX".into(), json!("init-drawer-layout"));
    }
    // load_blueprint_courses_ui, skipped when the action set the key itself or in minimal layouts
    let blueprint = (!minimal_layout).then(|| {
        course
            .and_then(|c| c.blueprint.as_ref())
            .filter(|_| !js_env.get("BLUEPRINT_COURSES_DATA").is_some_and(|v| !v.is_null() && v != &json!(false)))
    }).flatten();
    if let Some(bp) = blueprint {
        js_env.insert("BLUEPRINT_COURSES_DATA".into(), bp.data.clone());
        if bp.is_master {
            if let Some(t) = js_env.get_mut("NEW_USER_TUTORIALS").and_then(Value::as_object_mut) {
                t.insert("is_enabled".into(), json!(false));
            }
        }
    }
    if !page.borderless_lti && !page.in_rce_lti {
        if !page.mobile_embed {
            if let Some(badge) = course.and_then(|c| c.badge) {
                js_env.insert("badge_counts".into(), json!({ "submissions": badge }));
            }
        }
        let mut notices = page.notices.take().map(Value::Array)
            .unwrap_or_else(|| flash_notices(req, &page.flash_now, &page.flash_cleared));
        // `flash_notices`: `browser_supported?` first
        if !browser_supported(req) && req.params.get("embedded").is_none() && !req.ctx.unsupported_browser_dismissed {
            if let Value::Array(n) = &mut notices {
                n.insert(0, json!({
                    "type": "warning",
                    "content": { "html": unsupported_browser(shell.locale.as_str()) },
                    "classes": "unsupported_browser",
                }));
            }
        }
        js_env.insert("notices".into(), notices);
    }
    if page.in_rce_lti {
        js_env.insert("IN_RCE".into(), json!(true));
        js_env.insert("IGNORE_LTI_POST_MESSAGES".into(), json!(true));
    }
    let csp = page.csp.take().or_else(|| match &page.context {
        Some(c) => c.csp.clone(),
        None => shell.root_csp.clone(),
    });
    let csp_header = csp.map(|csp| {
        js_env.insert("csp".into(), json!(csp.env));
        csp.header
    });
    if page.active_tab.is_some() || !js_env.contains_key("active_context_tab") {
        js_env.insert("active_context_tab".into(), json!(page.active_tab));
    }
    let mut js_env = Value::Object(js_env);
    // a dotted key names a nested value (`DISCUSSION_TOPIC.ATTRIBUTES.x`)
    let raw: Vec<(&str, Value)> = page
        .raw_env_keys
        .iter()
        .copied()
        .chain(page.raw_env_paths.iter().map(String::as_str))
        .filter_map(|k| js_env.pointer(&format!("/{}", k.replace('.', "/"))).map(|v| (k, v.clone())))
        .collect();
    env::stringify_ids(&mut js_env);
    // `js_env` returns `{}` for a non-HTML format
    let js_env_off = !req.html_format && !page.force_html_format;
    if !req.ctx.format_html {
        let n = page.context_crumbs.min(page.crumbs.len());
        page.crumbs.drain(..n);
        let m = n.min(page.crumb_ids.len());
        page.crumb_ids.drain(..m);
    }
    for (k, v) in raw {
        if let Some(slot) = js_env.pointer_mut(&format!("/{}", k.replace('.', "/"))) {
            *slot = v;
        }
    }

    // bundles: the action's, then the layout's.
    // Normally `deferred_js_bundles` precede `js_bundles` (e.g. controller
    // `deferred_js_bundle` before view `js_bundle`), unless a bundle appears
    // in both (e.g. `eportfolios` controller `js_bundle` + view `deferred_js_bundle`).
    let deferred_after = page
        .deferred_js_bundles
        .iter()
        .any(|b| page.js_bundles.contains(b));
    let mut bundles: Vec<(&str, &str)> = vec![];
    if !page.in_rce_lti {
        let action_bundles: Vec<(&str, &str)> = if deferred_after {
            page.js_bundles
                .iter()
                .copied()
                .map(|b| (b, "window.bundles"))
                .chain(page.deferred_js_bundles.iter().copied().map(|b| (b, "window.deferredBundles")))
                .collect()
        } else {
            page.deferred_js_bundles
                .iter()
                .copied()
                .map(|b| (b, "window.deferredBundles"))
                .chain(page.js_bundles.iter().copied().map(|b| (b, "window.bundles")))
                .collect()
        };
        for (b, raw_container) in action_bundles
            .into_iter()
            .chain((!page.no_headers).then_some(("navigation_header", "window.bundles")))
            .chain((top_nav && !minimal_layout).then_some(("top_navigation_tools", "window.bundles")))
            .chain(blueprint.map(|bp| {
                (
                    if bp.is_master { "blueprint_course_master" } else { "blueprint_course_child" },
                    "window.bundles",
                )
            }))
        {
            let container = if raw_container == "window.deferredBundles"
                || defer_js_bundle(&deferred_js_setting, b)
            {
                "window.deferredBundles"
            } else {
                "window.bundles"
            };
            if !bundles.iter().any(|(name, c)| *name == b && *c == container) {
                bundles.push((b, container));
            }
        }
    } else if !page.no_headers {
        let container = if defer_js_bundle(&deferred_js_setting, "navigation_header") {
            "window.deferredBundles"
        } else {
            "window.bundles"
        };
        bundles.push(("navigation_header", container));
    }
    let entries = a.entries();
    let mut preloads: Vec<String> = vec![];
    for (b, _) in &bundles {
        for p in a.scripts_for(b) {
            if !entries.contains(&p) && !preloads.contains(&p) {
                preloads.push(p);
            }
        }
    }
    // `_new_nav_header` adds nav_tourpoints after the head's
    // include_js_bundles ran, so `_foot`'s second call emits it.
    // `lti/in_rce_launch` adds its `js_bundles` after `_head`.
    let mut foot_bundles: Vec<(&str, &str)> = if page.in_rce_lti {
        page.js_bundles
            .iter()
            .copied()
            .map(|b| (b, if defer_js_bundle(&deferred_js_setting, b) { "window.deferredBundles" } else { "window.bundles" }))
            .collect()
    } else {
        (tours && !page.no_headers && !minimal_layout && !bundles.iter().any(|(b, _)| *b == "nav_tourpoints"))
            .then_some((
                "nav_tourpoints",
                if defer_js_bundle(&deferred_js_setting, "nav_tourpoints") {
                    "window.deferredBundles"
                } else {
                    "window.bundles"
                },
            ))
            .into_iter()
            .collect()
    };
    let foot_preloads: Vec<String> = foot_bundles
        .iter()
        .flat_map(|(b, _)| a.scripts_for(b))
        .filter(|p| !entries.contains(p) && !preloads.contains(p))
        .collect();
    // `_head` ends with `deferred_js_bundle :usage_metrics if (load_usage_metrics? ||
    // load_consented_usage_metrics?)`, after its include_js_bundles ran
    if usage.loads() {
        foot_bundles.insert(0, ("usage_metrics", "window.deferredBundles"));
    }
    // K5Mode#set_k5_mode runs before HTML rendering. Elementary
    // classes have their own K-5 theme and take precedence.
    let k6 = page.context.as_ref().is_some_and(|c| c.k6_theme == true)
        && !page.css_bundles.contains(&"k5_theme")
        && matches!(crate::route_actions::find("GET", &req.path),
            Some(("course_paces" | "rubrics" | "gradebooks" | "files" | "assignments" | "groups"
                | "content_exports" | "context_modules" | "wiki_pages" | "new_quizzes" | "announcements"
                | "collaborations" | "discussion_topics" | "submissions" | "quizzes/quizzes" | "external_tools"
                | "courses" | "outcomes" | "context" | "content_migrations", _)));
    if k6 {
        page.css_bundles.insert(0, "k6_theme");
    }
    let mut css = vec![];
    for b in page
        .css_bundles
        .iter()
        .copied()
        .chain(tutorials_enabled.then_some("new_user_tutorials"))
        .chain(blueprint.map(|_| "blueprint_courses"))
    {
        // write-safety: the handler's own bundle names, the same for every request
        css.push(a.css_url(b, &variant).map_err(Fallback)?);
    }
    if !css.is_empty() && std::env::var("DISABLE_CSS_TRANSITIONS").as_deref().unwrap_or("1") == "1" && req.ctx.app.test_mode {
        // write-safety: a bundle every build has
        css.push(a.css_url("disable_transitions", &variant).map_err(Fallback)?);
    }
    let overrides = page.context.as_ref().and_then(|c| c.theme.as_ref()).map_or(&shell.brand_overrides, |t| &t.overrides);
    let global_includes = req.params.get("global_includes") != Some("0")
        && req.path != "/acceptable_use_policy"
        && !(bare && req.path.starts_with("/login") && shell.flag(Owner::Root, "login_registration_ui_identity"));
    let include_js = global_includes && !overrides.js.is_empty() && !matches!(
        crate::route_actions::find("GET", &req.path),
        Some(("block_editors", "show") | ("media_objects", "iframe_media_player"))
    );
    let fonts = fonts(a);
    let user_zone = js_env.get("TIMEZONE").and_then(Value::as_str).unwrap_or(&shell.time_zone);
    let user_zone = a.path_to_asset(&format!("timezone/{user_zone}.js"));
    let mut head_scripts = vec![crate::cdn::tag_source("javascripts", shell.brand_url_in(page.context.as_ref(), a, "js", false))];
    if !js_env_off {
        head_scripts.push(user_zone);
        if let Some(ctx_tz) = js_env.get("CONTEXT_TIMEZONE").and_then(Value::as_str) {
            head_scripts.push(a.path_to_asset(&format!("timezone/{ctx_tz}.js")));
        }
        let effective_locale = page.locale_override.unwrap_or(shell.locale.as_str());
        let bigeasy = crate::i18n::bigeasy_locale(effective_locale);
        head_scripts.push(a.path_to_asset(&format!("timezone/{bigeasy}.js")));
        // `include_head_js`: the moment locale's chunks, unless English
        let moment = crate::i18n::moment_locale(effective_locale);
        if moment != "en" {
            head_scripts.extend(a.scripts_for(&format!("moment/locale/{moment}")));
        }
    }

    // `preload_translation_file`, pushed onto `@content_for_head` by the
    // first `js_env` call
    let head_extra = match js_env.get("LOCALE_TRANSLATION_FILE").and_then(Value::as_str) {
        Some(file) if !js_env_off && !page.js_env_from_view && !page.skip_translation_preload && shell.locale != "en" => {
            let link = format!(r#"<link rel="preload" href="{file}" as="fetch" type="application/json" crossorigin="anonymous">"#);
            if page.head_extra.is_empty() { link } else { format!("{link}\n  {}", page.head_extra) }
        }
        _ => std::mem::take(&mut page.head_extra),
    };
    let right_side = page.right_side.filter(|r| !r.trim().is_empty());
    let left_side = page.left_side.filter(|l| !l.trim().is_empty());
    let wizard_box = page.wizard_box.filter(|w| !w.trim().is_empty());
    let collapse_course_menu = page.collapse_course_menu || shell.collapse_course_nav();
    let collapse_global_nav = shell.collapse_global_nav();
    let show_fixed_bottom = shell.acting_as().is_some() && (!page.no_headers || page.outer_frame);
    let content_only = req.params.boolean("content_only");
    // the header renders `external_tools/_global_nav_menu_items` for a user
    if !page.no_headers && !content_only && !shell.anonymous
        && let Some(m) = nav_tools.iter().find_map(|t| t.label_raise.as_deref())
    {
        return Err(Fallback::raised("ActionView::Template::Error", format!("{m} caused by {m}")));
    }
    let mut body: Vec<String> = page.body_classes.into_iter().map(str::to_string).collect();
    if page.mobile_embed {
        if shell.flag(Owner::User, "underline_all_links") {
            body.push("Underline-All-Links__enabled".into());
        }
    } else {
        if page.no_headers {
            body.push("no-headers".into());
        }
        if page.tabs.is_some() || left_side.is_some() {
            body.push("with-left-side".to_string());
            if !collapse_course_menu {
                body.push("course-menu-expanded".into());
            }
        }
        if right_side.is_some() {
            body.push("with-right-side".into());
        }
        if page.padless {
            body.push("padless-content".into());
        }
        if show_fixed_bottom {
            body.push("with-fixed-bottom".into());
        }
        if js_env.get("WIKI_PAGE").is_some_and(|v| !v.is_null()) {
            body.push("pages".into());
        }
        body.push(page.active_tab.as_deref().unwrap_or_default().to_string());
        if shell.flag(Owner::User, "underline_all_links") {
            body.push("Underline-All-Links__enabled".into());
        }
        if shell.acting_as().is_some() {
            body.push("is-masquerading-or-student-view".into());
        }
        if collapse_global_nav {
            body.push("primary-nav-transitions".into());
        } else {
            body.push("primary-nav-expanded".into());
        }
        if shell.flag(Owner::Root, "full_width_everywhere")
            || shell.flag(Owner::Root, "new_user_tutorial")
        {
            body.push("full-width".into());
        }
        if let Some(asset) = &page.context_asset {
            body.push(format!("context-{asset}"));
        }
        if shell.flag(Owner::Root, "responsive_student_grades_page") {
            body.push("responsive_student_grades_page".into());
        }
        if content_only {
            body.push("content-only".into());
        }
        if req.params.boolean("hide_global_nav") {
            body.push("hide-global-nav".into());
        }
    }
    let mut seen = std::collections::HashSet::new();
    body.retain(|c| seen.insert(c.clone()));

    let locale = page.locale_override.unwrap_or(shell.locale.as_str());
    let tabs: Vec<Tpl> = page
        .tabs
        .iter()
        .flatten()
        .map(|t| t.localized(locale).map(|t| Tpl::from_safe_string(t.html_in(page.active_tab.as_deref(), locale))))
        .collect::<Result<_, _>>()?;
    let enhanced_rubrics = page.context.as_ref().is_some_and(|c| c.enhanced_rubrics);
    let crumbs: Vec<Tpl> = page
        .crumbs
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let id = page.crumb_ids.get(i).and_then(|o| o.as_deref());
            context! { name => c.name, url => c.url, id => id }
        })
        .collect();
    let path = shell.fullpath.as_str();
    // `active_path?`: never true for an account's external tool page
    let nav_path = if page.account_external_tool { "" } else { path };
    let active_path = |prefix: &str| nav_path.starts_with(prefix);
    let title = page.title.unwrap_or_else(|| crate::i18n::t(locale, "layouts.head.default_page_title", "Canvas LMS", &[]));
    let header_title = page.header_title.unwrap_or_else(|| title.clone());
    // write-safety: `preflight`
    let (fonts_css, common_css, apple_touch_icon, favicon) = head_assets(req, shell, page.context.as_ref(), a)?;
    // the asset tag helpers put the CDN host on what the registry tracks
    let hosted = |p: String| a.hosted(asset_host.as_deref(), p);
    let hosted_all = |v: Vec<String>| v.into_iter().map(hosted).collect::<Vec<_>>();
    // `javascript_include_tag` of hosted paths: a relative one (`"https:/dist/.."`
    // under an empty CDN host) goes under `/javascripts/`
    let scripts = |v: Vec<String>| hosted_all(v).into_iter().map(|p| crate::cdn::tag_source("javascripts", p)).collect::<Vec<_>>();
    // `shared/_static_notices`: the theme editor preview notice, naming
    // `Context.get_account(@context) || @domain_root_account`
    // (`editing_brand_config` names no account: the theme-preview page)
    let theme_preview_editing = shell.brand_preview
        && req.params.get("previewing_from_themeeditor").is_none()
        && req.params.get("editing_brand_config").is_some();
    let mut theme_preview_note = false;
    let theme_preview_account = if shell.brand_preview
        && req.params.get("previewing_from_themeeditor").is_none()
        && !theme_preview_editing
    {
        let account_id = page.context.as_ref().map_or(shell.root.id, |c| c.account_id);
        theme_preview_note = if account_id == shell.root.id {
            shell.root_settings.truthy("sub_account_includes")
        } else {
            let row = canvas_db::accounts_rows::find_account(req.ctx.app.db.default_pool(), account_id)
                .await?
                // write-safety: the context's own account, read when its shell loaded
                .ok_or(Fallback::TEMPLATE_ERROR)?;
            canvas_policy::facts::Settings::parse(row.settings.as_deref()).truthy("sub_account_includes")
        };
        Some(account_id)
    } else {
        None
    };
    // `shared/_static_notices`: `show_bouncing_channel_message?`
    // (the bare and borderless layouts render no static notices)
    let bouncing_notice = shell.prefs.truthy("show_bouncing_channel_message") && (!page.borderless_lti || styleguide);
    // `microfrontend_overrides`: the session's, while the Setting allows them
    let session_overrides = req.ctx.session.as_ref().map_or(&[][..], |s| &s.microfrontend_overrides[..]);
    let microfrontend_overrides: Vec<[&str; 2]> = if session_overrides.is_empty()
        || canvas_db::settings::get(req.ctx.app.db.default_pool(), "allow_microfrontend_release_tag_override")
            .await?
            .as_deref()
            != Some("true")
    {
        vec![]
    } else {
        session_overrides.iter().map(|(a, u)| [a.as_str(), u.as_str()]).collect()
    };
    // `shared/_canvas_footer`
    let opensource_linkback = page.show_footer
        && canvas_db::settings::get(req.ctx.app.db.default_pool(), "show_opensource_linkback").await?.as_deref() == Some("true");
    // `@js_env[:ONETRUST_CONSENT_DOMAIN_ID].present?` in `layouts/_head` and the footer
    let onetrust = js_env.get("ONETRUST_CONSENT_DOMAIN_ID").and_then(Value::as_str).map(str::to_owned);
    let template_name = if styleguide {
        "styleguide.html"
    } else if bare {
        "bare.html"
    } else if page.in_rce_lti {
        "in_rce_lti.html"
    } else if page.borderless_lti {
        "borderless_lti.html"
    } else if page.mobile_embed {
        "mobile_embed.html"
    } else {
        "layout.html"
    };
    let oidc_host = crate::security_yml::oidc_auth_domain(&shell.host);
    let forwarding_origin = crate::security_yml::oidc_origin(&shell.base_url, &oidc_host);
    let storage = crate::inst_access::credentials_section("lti_platform_storage", req.ctx.app.test_mode);
    let forwarding_key = storage.as_ref().and_then(|c| c["signing_secret"].as_str()).unwrap_or(&a.jwt_key);
    let forwarding_js = a
        .url_for("javascripts/lti_post_message_forwarding.js")
        .unwrap_or_default();
    let dashboard_url = shell.dashboard_url()?;
    let html = templates()
        .get_template(template_name)
        .and_then(|t| {
            t.render(context! {
                title,
                header_title,
                font_preloads => hosted_all(fonts).into_iter().map(crate::cdn::repath).collect::<Vec<_>>(),
                fonts_css => hosted(fonts_css),
                brand_css => hosted(crate::cdn::tag_source("stylesheets", shell.brand_url_in(page.context.as_ref(), a, "css", false))),
                theme_preview_account,
                bouncing_notice,
                content_only,
                global_includes,
                include_js,
                account_css => &overrides.css,
                account_js => &overrides.js,
                theme_preview_editing,
                theme_preview_note,
                // `button_to` adds a token while forgery protection is on
                mfe_token => (!microfrontend_overrides.is_empty() && req.ctx.csrf.protect)
                    .then(|| canvas_core::csrf::mask(&req.ctx.csrf.token, random_pad())),
                microfrontend_overrides,
                meta_description => page.meta_description,
                allow_robot_indexing => page.allow_robot_indexing,
                include_recaptcha => page.include_recaptcha,
                meta_tags => Tpl::from_safe_string(page.meta_tags),
                theme_color => shell.brand_in(page.context.as_ref()).and_then(|b| b.value("ic-brand-global-nav-bgd")).unwrap_or("#334451"),
                head_js_env => !page.js_env_from_view && !js_env_off,
                onetrust_head => onetrust.clone().filter(|_| !page.js_env_from_view && !js_env_off),
                onetrust_domain_id => onetrust.filter(|_| !js_env_off),
                pre_cookie_consent => Tpl::from_safe_string(js_env["PRE_COOKIE_CONSENT"].as_str().unwrap_or("null").to_string()),
                common_css => hosted(common_css),
                css_bundles => hosted_all(css),
                apple_touch_icon => hosted(apple_touch_icon),
                favicon => hosted(favicon),
                head_extra => Tpl::from_safe_string(head_extra),
                head_before_css => Tpl::from_safe_string(page.head_before_css),
                bare_body => page.bare_body.map(Tpl::from_safe_string),
                inst => Tpl::from_safe_string(json_for_html(&{
                    let mut inst = serde_json::Map::new();
                    inst.insert("environment".into(), json!(if req.ctx.app.test_mode { "test" } else { "production" }));
                    if let Some(settings) = media_settings {
                        inst.insert("allowMediaComments".into(), json!(true));
                        inst.insert("kalturaSettings".into(), settings);
                    }
                    // `global_inst_object` keeps only truthy values
                    if shell.google_previews_disabled {
                        inst.insert("disableGooglePreviews".into(), json!(true));
                    }
                    inst.insert("logPageViews".into(), json!(true));
                    inst.insert("editorButtons".into(), json!(page.editor_buttons));
                    serde_json::Value::Object(inst)
                })),
                env => Tpl::from_safe_string(if js_env_off { "{}".to_string() } else { json_for_html(&js_env) }),
                handlebars_index => Tpl::from_safe_string(a.handlebars_index.clone()),
                remotes => Tpl::from_safe_string(
                    page.remotes.as_ref().map(json_for_html).unwrap_or_else(|| "{}".into())
                ),
                no_headers => page.no_headers,
                show_fixed_bottom,
                head_scripts => scripts(head_scripts),
                entries => scripts(entries),
                preloads => hosted_all(preloads),
                bundles => bundles.iter().map(|(b, c)| context! { name => b, container => c }).collect::<Vec<_>>(),
                foot_bundles => foot_bundles.iter().map(|(b, c)| context! { name => b, container => c }).collect::<Vec<_>>(),
                foot_preloads => hosted_all(foot_preloads),
                prefetches => Tpl::from_safe_string(page.prefetches),
                body_class => if bare {
                    if shell.acting_as().is_some() {
                        "bare-layout is-masquerading-or-student-view".to_string()
                    } else {
                        "bare-layout".to_string()
                    }
                } else {
                    body.join(" ")
                },
                top_nav,
                immersive_reader,
                show_notebook => show_notebook,
                show_study_assist => page.js_bundles.contains(&"study_assist"),
                tutorials_enabled,
                instui_topnav,
                crumbs,
                k5_subject_id => page.k5_subject_header.as_ref().map(|(id, _)| *id),
                k5_subject_name => page.k5_subject_header.as_ref().map(|(_, n)| Tpl::from_safe_string(super::nav::esc(n))),
                horizon_units_id => page.horizon_header.as_ref().map(|(id, _)| *id),
                horizon_units_name => page.horizon_header.as_ref().map(|(_, n)| Tpl::from_safe_string(super::nav::esc(n))),
                student_view_text => crate::i18n::t_inferred(locale, if course.is_some_and(|c| c.horizon) { "View as Learner" } else { "View as Student" }, &[]),
                enhanced_rubrics,
                observer_picker => course.is_some_and(|c| c.observer_picker),
                student_view_href => page.student_view_button,
                blueprint_button => course.is_some_and(|c| c.master_course),
                tabs => (!tabs.is_empty()).then_some(tabs),
                group_switch => group.is_some_and(|g| g.group_information.is_some()),
                term_subtitle => page.term_subtitle,
                nav_name => crate::i18n::t_inferred(locale, nav::nav_name(nav_path), &[]),
                hide_menu_text => crate::i18n::t_inferred(locale, if collapse_course_menu { nav::show_menu_text(nav_path) } else { nav::hide_menu_text(nav_path) }, &[]),
                locale,
                dir => if crate::i18n::rtl(locale) { "rtl" } else { "ltr" },
                dir_left => crate::i18n::direction(locale, "left"),
                dir_right => crate::i18n::direction(locale, "right"),
                crumbs_label => crate::i18n::t_inferred(locale, "breadcrumbs", &[]),
                // the home crumb is built before `get_context`
                my_dashboard => crate::i18n::t(&shell.crumb_locale, "links.dashboard", "My Dashboard", &[]),
                left_side_display => if collapse_course_menu { "none" } else { "block" },
                content => Tpl::from_safe_string(page.content),
                right_side => Tpl::from_safe_string(right_side.unwrap_or_default()),
                keyboard_navigation => page.keyboard_navigation.map(Tpl::from_safe_string),
                left_side => left_side.map(Tpl::from_safe_string),
                wizard_box => wizard_box.map(Tpl::from_safe_string),
                show_footer => page.show_footer,
                opensource_linkback,
                // `lti/platform_storage/_forwarding_frame`: none on login pages
                forwarding_frame => !req.path.starts_with("/login"),
                forwarding_url => format!(
                    "{}/post_message_forwarding?rev={}&token={}",
                    forwarding_origin, a.forwarding_rev, parent_domain_jwt(&shell.host, forwarding_key)
                ),
                forwarding_js,
                high_contrast => hc,
                dashboard_url => &dashboard_url,
                avatar_url => shell.avatar_url,
                avatars_enabled => shell.avatars_enabled,
                user_short_name => shell.user.short_name(),
                adminable => shell.adminable(),
                has_groups => shell.has_groups,
                k5_user => if course.is_none() && !js_env_off {
                    shell.outside_course_observer.as_ref().map_or(shell.k5_user, |o| o.k5_user)
                } else {
                    shell.k5_user
                },
                anonymous => shell.anonymous,
                masquerade => shell.acting_as().map(|m| context! {
                    real_user_id => m.real_user_id,
                    student_view_course => m.student_view_course,
                }),
                collapse_global_nav,
                page_views_enabled,
                global_nav_tools => nav_tools,
                page_view_id => pv_record.as_ref().map(|(id, _)| id.as_str()),
                active => context! {
                    profile => active_path("/profile"),
                    accounts => active_path("/accounts"),
                    // `current_page?(dashboard_url)`
                    dashboard => if dashboard_url.contains('?') {
                        format!("{}{}", shell.base_url, req.fullpath) == dashboard_url
                    } else {
                        format!("{}{}", shell.base_url, req.path) == dashboard_url
                    },
                    courses => active_path("/courses"),
                    groups => active_path("/groups"),
                    calendar => active_path("/calendar"),
                    conversations => active_path("/conversations"),
                    history => active_path("/history"),
                },
                svg => svgs(shell.help_link_svg, shell.k12()),
                show_career_switch => shell.show_career_switch,
                career_name => crate::i18n::t_inferred(locale, "Canvas Career", &[]),
                help_link_name => Tpl::from_safe_string(super::nav::esc(&shell.help_link_name)),
            })
        })
        .map_err(|e| Fallback::template_error(template_name, &e))?;
    // `set_badge_counts_for` in the application layout: the request's last
    // fallback is behind it
    if let Some(w) = badge_write {
        w.apply(pool).await?;
    }

    let mut res = (StatusCode::OK, html).into_response();
    res.extensions_mut().insert(super::LayoutRendered);
    let h = res.headers_mut();
    let set = |h: &mut axum::http::HeaderMap, k: &'static str, v: &str| {
        h.insert(k, HeaderValue::from_str(v).expect("header value"));
    };
    set(h, "content-type", "text/html; charset=utf-8");
    set(h, "cache-control", "no-store");
    set(h, "pragma", "no-cache");
    set(h, "x-content-type-options", "nosniff");
    set(h, "x-xss-protection", "1; mode=block");
    set(h, "x-download-options", "noopen");
    set(h, "x-permitted-cross-domain-policies", "none");
    set(h, "referrer-policy", "no-referrer-when-downgrade");
    if !shell.anonymous {
        set(h, "x-canvas-user-id", &shell.global_id(shell.user.id).to_string());
    }
    if let Some(m) = &shell.masquerade {
        set(h, "x-canvas-real-user-id", &shell.global_id(m.real_user_id).to_string());
    }
    // set_response_headers: `HostUrl.context_hosts` is the default host, plus extra frame ancestors
    let csp_header = csp_header.unwrap_or_default();
    let mut ancestors = vec![shell.default_host.as_str()];
    for extra in &page.extra_frame_ancestors {
        if !ancestors.contains(&extra.as_str()) {
            ancestors.push(extra.as_str());
        }
    }
    set(h, "content-security-policy", &format!("{csp_header}frame-ancestors 'self' {};", ancestors.join(" ")));
    let masked = canvas_core::csrf::mask(&req.ctx.csrf.token, random_pad());
    h.append(header::SET_COOKIE, HeaderValue::from_str(&crate::session::csrf_set_cookie(&masked)).expect("cookie"));
    // `observed_users` inside `use_classic_font?` deletes the picker cookie
    // when `@selected_observed_user == users.first` outside a course.
    if course.is_none() && !js_env_off {
        if let Some(name) = shell.outside_course_observer.as_ref().and_then(|o| o.clear_cookie_name.as_deref()) {
            let val = format!("{name}=; path=/; max-age=0; expires=Thu, 01 Jan 1970 00:00:00 GMT");
            if let Ok(hv) = HeaderValue::from_str(&val) {
                h.append(header::SET_COOKIE, hv);
            }
        }
    }
    Ok(res)
}

/// `ApplicationController#unsupported_browser` in `locale`.
fn unsupported_browser(locale: &str) -> String {
    let url = crate::i18n::t(
        locale,
        "community.basics_browser_requirements",
        "https://community.canvaslms.com/t5/Canvas-Basics-Guide/What-are-the-browser-and-computer-requirements-for-Canvas/ta-p/66",
        &[],
    );
    let wrapper = format!(r#"<a href="{}">\1</a>"#, crate::redirect::html_escape(&url));
    crate::i18n::t_wrapped(
        locale,
        "",
        "Your browser does not meet the minimum requirements for Canvas. Please visit the *Canvas Community* for a complete list of supported browsers.",
        &[],
        &[&wrapper],
    )
}

/// `ApplicationController#browser_supported?`: a user agent the session
/// hasn't checked is checked and stored in it.
fn browser_supported(req: &Req) -> bool {
    let ua = req.user_agent.as_deref().unwrap_or("");
    let key = crate::browser_support::key(ua);
    let session = req.ctx.session.as_ref();
    if session.and_then(|s| s.browser_key) == Some(key) {
        return session.and_then(|s| s.browser_supported).unwrap_or(false);
    }
    let supported = crate::browser_support::supported(ua);
    if let Some(w) = &req.ctx.session_writes {
        w.set_browser(key, supported);
    }
    supported
}

/// `ApplicationController#flash_notices` for the session's flash.
/// `flash_now` entries win over the session's, as `flash.now[key]=` overwrites.
fn flash_notices(req: &Req, flash_now: &[(&'static str, String)], cleared: &[&'static str]) -> Value {
    let flash = req.ctx.session.as_ref().and_then(|s| s.flash.as_deref()).unwrap_or(&[]);
    let get = |k: &str| {
        flash_now
            .iter()
            .find(|(key, _)| *key == k)
            .map(|(_, v)| v.as_str())
            .or_else(|| flash.iter().find(|(key, _)| key == k && !cleared.contains(&k)).map(|(_, v)| v.as_str()))
    };
    let mut out = vec![];
    for (key, icon) in [("error", "warning"), ("warning", "warning"), ("info", "info")] {
        if let Some(m) = get(key) {
            out.push(json!({ "type": key, "content": m, "icon": icon }));
        }
    }
    let notice = match get("html_notice") {
        Some(h) => Some(json!({ "html": h })),
        None => get("notice").map(|m| json!(m)),
    };
    if let Some(content) = notice {
        out.push(json!({ "type": "success", "content": content, "icon": "check" }));
    }
    Value::Array(out)
}

/// Oj.optimize_rails prints integral doubles in signed long range
/// with a decimal point, and other doubles with 16 significant digits.
struct RailsJson;

impl serde_json::ser::Formatter for RailsJson {
    fn write_f64<W: ?Sized + std::io::Write>(&mut self, writer: &mut W, value: f64) -> std::io::Result<()> {
        if value.fract() == 0.0 && (i64::MIN as f64..-(i64::MIN as f64)).contains(&value) {
            return write!(writer, "{}.0", value as i64);
        }
        let scientific = format!("{value:.15e}");
        let (mantissa, exponent) = scientific.split_once('e').expect("finite float");
        let exponent = exponent.parse::<i32>().expect("decimal exponent");
        if !(-4..16).contains(&exponent) {
            let digits = mantissa.trim_end_matches('0').trim_end_matches('.');
            return write!(writer, "{digits}e{exponent:+03}");
        }
        let precision = (15 - exponent) as usize;
        let decimal = format!("{value:.precision$}");
        let digits = if precision == 0 { &decimal } else { decimal.trim_end_matches('0').trim_end_matches('.') };
        // `oj_dump_float_printf`: a 16-digit print of 17+ characters ending in
        // 0001 or 9999 is a round-off, so Oj prints `Float#to_s` (shortest) instead
        if digits.len() >= 17 && (digits.ends_with("0001") || digits.ends_with("9999")) {
            return write!(writer, "{value}");
        }
        writer.write_all(digits.as_bytes())
    }
}

/// `to_json` as ActiveSupport writes it into a page: `<`, `>`, `&`, and the
/// JS line separators escaped.
pub fn json_for_html(v: &Value) -> String {
    use serde::Serialize;
    let mut buf = Vec::new();
    v.serialize(&mut serde_json::Serializer::with_formatter(&mut buf, RailsJson)).expect("serialize page JSON");
    let raw = String::from_utf8(buf).expect("JSON is UTF-8");
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

/// `Lti::PlatformStorageController.parent_domain_jwt`: HS512 over
/// `{parent_domain:}` with no expiry.
fn parent_domain_jwt(domain: &str, key: &str) -> String {
    let head = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"HS512"}"#);
    let body = URL_SAFE_NO_PAD.encode(json!({ "parent_domain": domain }).to_string());
    let signing = format!("{head}.{body}");
    let mut mac = Hmac::<Sha512>::new_from_slice(key.as_bytes()).expect("any key length");
    mac.update(signing.as_bytes());
    format!("{signing}.{}", URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

/// Random UUID v4 string (`SecureRandom.uuid`).
pub fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn random_pad() -> [u8; canvas_core::csrf::TOKEN_LEN] {
    let mut b = [0; canvas_core::csrf::TOKEN_LEN];
    getrandom::fill(&mut b).expect("OS randomness");
    b
}

/// `js_env` as a JSON action reads it (`@include_js_env = true`, as
/// `services_api#rce_config` does): the global keys plus the context's,
/// before any action adds its own and before ids are stringified.
pub async fn json_env(req: &Req, shell: &Shell, context: Option<&env::ContextEnv>) -> Result<serde_json::Map<String, Value>, Fallback> {
    let a = assets::get().map_err(Fallback)?;
    let pool = req.ctx.app.db.default_pool();
    let rce_age = rce_auto_save_max_age_ms(pool).await?;
    let key = req.ctx.app.encryption_keys.current();
    let asset_host = crate::cdn::asset_host(&req.scheme);
    let mut js_env = env::base(&Inputs {
        session_timezone: req.params.get("session_timezone"),
        shell,
        assets: a,
        asset_host: asset_host.as_deref(),
        encryption_key: key,
        rails_env: if req.ctx.app.test_mode { "test" } else { "production" },
        rce_auto_save_max_age_ms: rce_age,
        context,
        user_context: false,
        top_nav_scopes: None,
        page_view_update_url: None,
        usage: &env::UsageMetrics::load(req, shell).await?,
    })
    .map_err(Fallback)?;
    if let Some(c) = context {
        js_env.insert("context_asset_string".into(), json!(c.asset_string));
    }
    for (k, v) in context.and_then(|c| c.course.as_ref()).iter().flat_map(|c| c.features.iter()) {
        js_env["FEATURES"][*k] = v.clone();
    }
    Ok(js_env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jwt_matches_rails_shape() {
        let t = parent_domain_jwt("127.0.0.1:3000", "k");
        assert!(t.starts_with("eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzUxMiJ9.eyJwYXJlbnRfZG9tYWluIjoiMTI3LjAuMC4xOjMwMDAifQ."));
    }

    #[test]
    fn uuid_v4_has_valid_shape() {
        let u = uuid_v4();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
    }

    #[test]
    fn json_matches_oj_for_notification_preferences() {
        assert_eq!(json_for_html(&json!([1e-5, 1e18, 1e19, 1.25, 1e-4, -0.0, 0.12345678901234568])),
                   "[1e-05,1000000000000000000.0,1e+19,1.25,0.0001,0.0,0.1234567890123457]");
        // the round-off check: 0.94 prints 0.9399999999999999 at 16 digits
        assert_eq!(json_for_html(&json!([0.94, 0.1 + 0.7, 0.1 + 0.2])), "[0.94,0.7999999999999999,0.3]");
    }

    #[test]
    fn json_is_script_safe() {
        assert_eq!(json_for_html(&json!({"a": "</script>&"})), "{\"a\":\"\\u003c/script\\u003e\\u0026\"}");
    }
}

impl Page {
    /// `page_has_instui_topnav` snapshots the trail when called. A later
    /// unauthorized render can then clear the mobile navigation.
    pub fn snapshot_breadcrumbs(&mut self) {
        let crumbs: Vec<Value> = self.crumbs.iter().map(|c| json!({ "name": c.name, "url": c.url })).collect();
        self.env.insert("breadcrumbs".into(), json!(crumbs));
    }
}
