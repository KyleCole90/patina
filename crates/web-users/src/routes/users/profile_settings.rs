//! `ProfileController#settings` HTML page (`GET /profile/settings`)
//! and `ProfileController#show` delegation (`GET /profile` when `!enable_profiles`).
//!
//! Matches `app/controllers/profile_controller.rb#settings`,
//! `app/views/profile/profile.html.erb`, `_ways_to_contact.html.erb`,
//! `_access_token.html.erb`, `_email_select.html.erb`, `_sms_select.html.erb`,
//! and `app/views/shared/_locale_warning.html.erb`.

pub use canvas_web_core::routes::users::profile_settings::*;
use std::fmt::Write as _;

use axum::extract::{Request, State};
use axum::response::Response;
use canvas_db::users_rows as db;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::redirect::html_escape as html_esc;
use crate::api::Fallback;
use crate::page::error_pages::ErrorAt;
use crate::page;
use crate::page::{Crumb, Page, Req, Shell, nav};

pub async fn profile_show_self(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |r| profile_show_self_page(r, headers)).await
}

async fn profile_show_self_page(mut req: Req, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return super::reject_student_view_page(&req, &shell, &headers).await;
    }
    if shell.root_settings.truthy("enable_profiles") {
        return profile_show_own(req, shell).await;
    }
    settings_page_with_shell(req, shell, headers).await
}

pub async fn profile_show_about(
    State(app): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| about_page(req, id, headers)).await
}

/// `GET /about/:id` (`ProfileController#show` with `params[:id]`).
async fn about_page(mut req: Req, raw_id: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let pool = req.ctx.app.db.default_pool();
    // `require_user_for_private_profile`: `api_find(User, id)`, before any login check
    let me = req.ctx.login.as_ref().map(|l| l.user.id);
    let Some(id) = crate::api::find::user_id(pool, req.ctx.domain_root_account.id, me, &raw_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::default()));
    };
    let shell = Shell::load(&req).await?;
    let Some(target) = db::find_user_for_profile_settings(pool, id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if shell.fake_student() {
        return super::reject_student_view_page(&req, &shell, &headers).await;
    }
    if !shell.root_settings.truthy("enable_profiles") {
        return settings_page_with_shell(req, shell, headers).await;
    }
    if id == shell.user.id {
        return profile_show_own(req, shell).await;
    }
    profile_show_other(req, shell, target).await
}

/// `ProfileController#show` for another user: `profile_data` without the
/// owner's edit permissions, so no `ENV.PROFILE` and a read-only form.
async fn profile_show_other(req: Req, shell: Shell, target: db::ProfileSettingsUserRow) -> Result<Response, Fallback> {
    let Some(common) = profile_contexts(&req, &shell, target.id).await? else {
        // `render :unauthorized` is the profile's own template, with HTTP 200.
        let page = Page {
            title: Some("Private profile".into()),
            js_env_from_view: true,
            active_tab: Some("profile".into()),
            content: "<div class=\"container\">\n  <div class=\"row\">\n    <div class=\"span12\">This profile is private.</div>\n  </div>\n</div>\n".into(),
            ..Page::default()
        };
        return page::render(&req, &shell, page).await;
    };
    let form = render_other_profile_form(&req, &shell, &target, common, None).await?;
    let tid = target.id;
    let short_name = target.short_name.clone().or_else(|| target.name.clone()).unwrap_or_default();
    let mut main = String::with_capacity(form.len() + 256);
    main.push_str("  <div class=\"header-block legacy\">\n    <div  class=\"account-info-block\">\n");
    if shell.avatars_enabled {
        let reported = req.ctx.session.as_ref().is_some_and(|s| s.reported_avatars.contains(&tid));
        let (url, alt) = if reported {
            ("/images/messages/avatar-50.png".into(), "")
        } else {
            let pool = req.ctx.app.db.default_pool();
            let profile = canvas_db::users::profile(pool, tid).await?.ok_or(Fallback::NOT_FOUND)?;
            let email = canvas_db::users::email(pool, tid).await?;
            let url = Shell::avatar_url_for(&req, &shell.root, &shell.root_settings, true, &profile, email.as_deref()).await?;
            (url, short_name.as_str())
        };
        let _ = writeln!(main,
            "<div class=\"image-block-image profile-avatar-wrapper\">\n<span class=\"fs-exclude avatar \" style=\"background-image: url({});width: 128px;height: 128px\"><span class=\"screenreader-only\">{}</span></span>\n</div>",
            html_esc(&url), html_esc(alt),
        );
    }
    main.push_str(&form);
    main.push_str("    </div>\n    <div  class=\"button-area-block\">\n    </div>\n  </div>\n");
    let content = profile_page_html(&main, &shell.locale);

    let mut env = Map::new();
    env.insert("enable_gravatar".into(), Value::Bool(shell.root_settings.not_false("enable_gravatar")));
    let crumbs = if shell.flag(page::Owner::Root, "instui_nav") {
        vec![
            Crumb::link(short_name, format!("/about/{tid}")),
            Crumb::text(crate::i18n::t_inferred(&shell.locale, "Profile", &[])),
        ]
    } else {
        vec![Crumb::link(crate::i18n::t(&shell.locale, "profile.crumbs.settings_frd", "%{user}'s Profile", &[("user", &short_name)]), format!("/about/{tid}"))]
    };
    let page = Page {
        title: Some("User Profile".into()),
        js_bundles: vec!["profile_show"],
        css_bundles: vec!["profile_show", "tinymce"],
        body_classes: vec!["not-editing"],
        env,
        crumbs,
        // no `@context` for another user's profile, so no section tabs
        active_tab: Some("profile".into()),
        instui_topnav: true,
        content,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

async fn profile_show_own(req: Req, shell: Shell) -> Result<Response, Fallback> {
    let OwnProfile { profile, short_name, main_html } = own_profile_main(&req, &shell).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let mut env = Map::new();
    env.insert("enable_gravatar".into(), Value::Bool(shell.root_settings.not_false("enable_gravatar")));
    if let Some(p) = profile {
        env.insert("PROFILE".into(), Value::Object(p));
    }
    let folder_id = db::get_or_create_profile_pics_folder(pool, me, shell.root.id, now).await?;
    env.insert("folder_id".into(), json!(folder_id));
    let content = profile_page_html(&main_html, &shell.locale);
    let crumbs = if shell.flag(page::Owner::Root, "instui_nav") {
        vec![
            Crumb::link(short_name, format!("/about/{me}")),
            Crumb::text(crate::i18n::t_inferred(&shell.locale, "Profile", &[])),
        ]
    } else {
        vec![Crumb::link(crate::i18n::t(&shell.locale, "profile.crumbs.settings_frd", "%{user}'s Profile", &[("user", &short_name)]), format!("/about/{me}"))]
    };
    let page = Page {
        // `known_user` is a `MessageableUser` record: `js_env` stringifies ids
        // only in hashes, so its `as_json` keeps the integer id
        raw_env_keys: vec!["PROFILE.known_user"],
        title: Some("User Profile".into()),
        js_bundles: vec!["profile_show"],
        css_bundles: vec!["profile_show", "tinymce"],
        body_classes: vec!["not-editing"],
        env,
        crumbs,
        tabs: Some(nav::profile_tabs(&shell)),
        active_tab: Some("profile".into()),
        context_asset: Some(format!("user_{me}")),
        context_in_env: true,
        instui_topnav: true,
        content,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

/// `profile/profile.html.erb` around `shared/_profile_main`.
fn profile_page_html(main: &str, l: &str) -> String {
    let heading = html_esc(&crate::i18n::t_inferred(l, "User Profile", &[]));
    format!("<div class=\"ic-Profile-layout\">\n  <h1>{heading}</h1>\n\n  <div class=\"ic-Profile-layout__Primary\">\n    \n{main}  </div>\n</div>\n")
}

pub(super) async fn service_available(ctx: &crate::ctx::Ctx, name: &str) -> Result<bool, Fallback> {
    let root = canvas_db::accounts::layout(ctx.app.db.default_pool(), ctx.domain_root_account.id)
        .await?.ok_or(Fallback::NOT_FOUND)?;
    let allowed = root.allowed_services.as_deref();
    let settings = ServiceSettings::load(ctx, allowed).await?;
    Ok(settings.enabled(allowed, name))
}
