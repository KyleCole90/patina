//! HTML page handlers for `inbox`:
//! - `GET /conversations` (`ConversationsController#index` HTML)
//! - `GET /search/all_courses` (`SearchController#all_courses` HTML / XHR)

use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use canvas_db::feature_flags::ContextRef;
use canvas_db::inbox_store;
use canvas_flags::{Env, Target};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{Fallback, Page as ApiPage};
use crate::page::{self, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

pub async fn inbox_index(app: AppState, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| inbox_index_page(req, headers)).await
}

async fn inbox_index_page(mut req: Req, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    let me = req.ctx.login.as_ref().map(|l| l.user.id);
    let fake = match me {
        Some(me) => crate::auth::is_fake_student(req.ctx.app.db.default_pool(), me).await?,
        None => false,
    };
    if let Some(scope) = req.params.get("redirect_scope").filter(|_| !fake) {
        let loc = format!("/conversations?scope={}", crate::api::params::cgi_escape(scope));
        let mut res = (StatusCode::FOUND, "").into_response();
        res.headers_mut().insert(
            header::LOCATION,
            HeaderValue::from_str(&loc).expect("CGI.escape gives printable ASCII"),
        );
        return Ok(res);
    }

    // `conversations#index` ignores `embed`
    req.ctx.localized = true;
    let shell = Shell::load_allow_embed(&req).await?;
    // reject_student_view_student
    if shell.fake_student() {
        return crate::routes::users::reject_student_view_page(&req, &shell, &headers).await;
    }
    let pool = req.ctx.app.db.default_pool();
    if inbox_store::shard_count(pool).await? > 1 {
        return Err(Fallback("multi-shard environment"));
    }

    let me = shell.user.id;
    let root_id = shell.root.id;
    let site_admin_id = shell.site_admin;

    // @current_user.reset_unread_conversations_counter
    inbox_store::reset_unread_conversations_counter(pool, me).await?;

    // @current_user.conversation_attachments_folder
    let folder_id = inbox_store::get_or_create_conversation_attachments_folder(
        pool,
        me,
        root_id,
        req.ctx.clock.now_naive(),
    )
    .await?;

    // Feature flags on SiteAdmin and Root
    let fenv = Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin_id),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let sa_target = Target::existing(&fenv, ContextRef::Account(site_admin_id))
        .await?;
    let root_target = Target::existing(&fenv, ContextRef::Account(root_id))
        .await?;

    let inbox_settings_ff = fenv.feature_enabled(&sa_target, "inbox_settings").await?;
    let apollo_caching = fenv.feature_enabled(&sa_target, "apollo_caching").await?;
    let react_inbox_labels = fenv.feature_enabled(&sa_target, "react_inbox_labels").await?;
    let inbox_sis_id_for_duplicates = fenv
        .feature_enabled(&sa_target, "inbox_sis_id_for_duplicates")
        .await?;
    let translate_inbox_messages = fenv
        .feature_enabled(&root_target, "translate_inbox_messages")
        .await?;

    // valid_account_context?(@domain_root_account) & inbox_settings_student?
    let sub_accounts = inbox_store::user_associated_sub_accounts(pool, me, root_id).await?;
    let mut scope = canvas_policy::load::Scope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(root_id), AccountId(site_admin_id)],
        courses: vec![],
    };
    for aid in &sub_accounts {
        scope.accounts.push(AccountId(*aid));
    }
    let facts = canvas_policy::load::load(pool, &scope).await?;
    let now = req.ctx.clock.now_naive();
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let (can_message_account_context, admin_settings_user) = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            let root_acc = &facts.accounts[&AccountId(root_id)];
            let can_root = root_acc.root.is_none()
                && (p.grants(root_acc, Some(UserId(me)), "read_roster")
                    || sub_accounts.iter().any(|aid| {
                        facts
                            .accounts
                            .get(&AccountId(*aid))
                            .is_some_and(|a| p.grants(a, Some(UserId(me)), "read_roster"))
                    }));
            let is_admin = p.grants(root_acc, Some(UserId(me)), "manage_account_settings")
                || p.grants(root_acc, Some(UserId(me)), "manage_site_settings");
            (can_root, is_admin)
        })
        .await?;

    let enrollment_types = inbox_store::active_inbox_enrollment_types(pool, me, root_id).await?;
    let active_student = enrollment_types.iter().any(|t| {
        matches!(
            t.as_str(),
            "StudentEnrollment" | "StudentViewEnrollment" | "ObserverEnrollment"
        )
    });
    let active_non_student = enrollment_types.iter().any(|t| {
        matches!(
            t.as_str(),
            "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment"
        )
    });
    let is_student = !(active_non_student || (admin_settings_user && !active_student));

    let max_group_size: i64 = canvas_db::settings::get(pool, "max_group_conversation_size")
        .await?
        .map_or(100, |v| crate::api::paginate::ruby_to_i(&v));

    let enable_sig = shell.root_settings.truthy("enable_inbox_signature_block");
    let disable_sig_stu = shell
        .root_settings
        .truthy("disable_inbox_signature_block_for_students");
    let enable_auto = shell.root_settings.truthy("enable_inbox_auto_response");
    let disable_auto_stu = shell
        .root_settings
        .truthy("disable_inbox_auto_response_for_students");

    let sig_enabled = inbox_settings_ff && enable_sig && (!is_student || !disable_sig_stu);
    let auto_enabled = inbox_settings_ff && enable_auto && (!is_student || !disable_auto_stu);

    let uuid = shell.user.uuid.as_deref().unwrap_or_default();
    let cache_key = ruby_base64_encode64(format!("{uuid}jamDN74lLSmfnmo74Hb6snyBnmc6q").as_bytes());

    let mut conv_hash = Map::new();
    conv_hash.insert("ATTACHMENTS_FOLDER_ID".into(), json!(folder_id.to_string()));
    conv_hash.insert("ACCOUNT_CONTEXT_CODE".into(), json!(format!("account_{root_id}")));
    conv_hash.insert("CAN_MESSAGE_ACCOUNT_CONTEXT".into(), json!(can_message_account_context));
    conv_hash.insert("MAX_GROUP_CONVERSATION_SIZE".into(), json!(max_group_size));
    conv_hash.insert("INBOX_SIGNATURE_BLOCK_ENABLED".into(), json!(sig_enabled));
    conv_hash.insert("INBOX_AUTO_RESPONSE_ENABLED".into(), json!(auto_enabled));

    let mut env = Map::new();
    env.insert("CONVERSATIONS".into(), Value::Object(conv_hash));
    env.insert("apollo_caching".into(), json!(apollo_caching));
    env.insert("conversation_cache_key".into(), json!(cache_key));
    env.insert("react_inbox_labels".into(), json!(react_inbox_labels));
    env.insert("inbox_sis_id_for_duplicates".into(), json!(inbox_sis_id_for_duplicates));
    env.insert(
        "inbox_translation_languages".into(),
        if translate_inbox_messages {
            translation_languages(&shell.locale)
        } else {
            json!([])
        },
    );
    env.insert("inbox_translation_enabled".into(), json!(translate_inbox_messages));
    env.insert("cedar_translation".into(), json!(true));

    let page = Page {
        title: Some(crate::i18n::t_inferred(&shell.locale, "Inbox", &[])),
        js_bundles: vec!["inbox"],
        css_bundles: vec!["canvas_inbox"],
        env,
        instui_topnav: true,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

/// Ruby `Base64.encode64`: standard base64 wrapped at 60 characters with `\n`
/// and a trailing `\n`.
fn ruby_base64_encode64(bytes: &[u8]) -> String {
    let raw = STANDARD.encode(bytes);
    let mut out = String::with_capacity(raw.len() + raw.len() / 60 + 2);
    for chunk in raw.as_bytes().chunks(60) {
        out.push_str(std::str::from_utf8(chunk).expect("ascii"));
        out.push('\n');
    }
    if out.is_empty() {
        out.push('\n');
    }
    out
}

/// `Translation.languages` sorted by English name (matches ICU root collation).
/// `Translation.languages` in `locale`: each name through `I18n.t`, sorted
/// by `Canvas::ICU.collation_key` of the name under the locale's collator.
/// The orders below are what Rails gives for each of its locales (ICU 70,
/// probed on the test server); any other locale sorts as `en`.
fn translation_languages(locale: &str) -> Value {
    const NAMES: [(&str, &str); 10] = [
        ("ca", "Catalan"),
        ("de", "German"),
        ("en", "English"),
        ("es", "Spanish"),
        ("fr", "French"),
        ("nl", "Dutch"),
        ("pt-BR", "Portuguese (Brazil)"),
        ("ru", "Russian"),
        ("sv", "Swedish"),
        ("zh-Hans", "Chinese (Simplified)"),
    ];
    let order = match locale {
        "cy" => "de,ca,fr,nl,pt-BR,ru,en,es,sv,zh-Hans",
        "da" | "da-x-k12" | "is" | "sv" | "sv-x-k12" => "en,fr,nl,ca,zh-Hans,pt-BR,ru,es,sv,de",
        "de" => "zh-Hans,de,en,fr,nl,ca,pt-BR,ru,sv,es",
        "es" | "pt" | "pt-BR" => "de,ca,zh-Hans,es,fr,nl,en,pt-BR,ru,sv",
        "es-ES" => "de,ca,zh-Hans,es,fr,en,nl,pt-BR,ru,sv",
        "fa" => "de,es,en,ru,sv,fr,ca,nl,zh-Hans,pt-BR",
        "fi" => "en,es,nl,ca,zh-Hans,pt-BR,fr,sv,de,ru",
        "fr" | "fr-CA" => "de,en,ca,zh-Hans,es,fr,nl,pt-BR,ru,sv",
        "ga" => "en,ca,fr,de,nl,pt-BR,ru,zh-Hans,es,sv",
        "hi" => "en,ca,zh-Hans,de,nl,pt-BR,fr,ru,es,sv",
        "ht" => "de,en,ca,zh-Hans,fr,nl,es,pt-BR,ru,sv",
        "hu" => "en,zh-Hans,fr,nl,ca,de,ru,pt-BR,es,sv",
        "id" => "nl,ca,en,de,zh-Hans,pt-BR,fr,ru,es,sv",
        "it" => "ca,zh-Hans,fr,en,nl,pt-BR,ru,es,sv,de",
        "ja" => "nl,ca,sv,es,de,fr,pt-BR,ru,en,zh-Hans",
        "ko" => "nl,de,ru,sv,es,en,zh-Hans,ca,pt-BR,fr",
        "mi" => "ca,zh-Hans,es,sv,en,pt-BR,ru,nl,de,fr",
        "ms" => "nl,ca,zh-Hans,en,de,fr,pt-BR,ru,es,sv",
        "nb" | "nb-x-k12" => "en,zh-Hans,fr,ca,nl,pt-BR,ru,es,sv,de",
        "nl" => "ca,zh-Hans,de,en,fr,nl,pt-BR,ru,es,sv",
        "nn" => "zh-Hans,en,fr,nl,ca,pt-BR,ru,es,sv,de",
        "pl" => "en,zh-Hans,fr,es,nl,ca,de,pt-BR,ru,sv",
        "ru" => "en,nl,es,ca,zh-Hans,de,pt-BR,ru,fr,sv",
        "sl" => "en,fr,ca,zh-Hans,de,nl,pt-BR,ru,es,sv",
        "th" => "ca,zh-Hans,nl,pt-BR,fr,de,ru,es,sv,en",
        "tr" => "de,zh-Hans,fr,nl,en,es,sv,ca,pt-BR,ru",
        "vi" => "en,pt-BR,ca,de,nl,ru,fr,es,sv,zh-Hans",
        "zh-Hans" => "de,ru,fr,nl,ca,zh-Hans,pt-BR,sv,es,en",
        "zh-Hant" => "ca,es,fr,ru,en,nl,sv,pt-BR,de,zh-Hans",
        _ => "ca,zh-Hans,nl,en,fr,de,pt-BR,ru,es,sv",
    };
    let list: Vec<Value> = order
        .split(',')
        .filter_map(|id| NAMES.iter().find(|(i, _)| *i == id))
        .map(|(id, name)| {
            let translated = format!("Translated to {name}");
            json!({
                "id": id,
                "name": crate::i18n::t_inferred(locale, name, &[]),
                "translated_to_name": crate::i18n::t_inferred(locale, &translated, &[]),
            })
        })
        .collect();
    Value::Array(list)
}

// ---------------------------------------------------------------------------
// GET /search/all_courses (`SearchController#all_courses`)
// ---------------------------------------------------------------------------

pub async fn all_courses(axum::extract::State(app): axum::extract::State<AppState>, req: Request) -> Response {
    let xhr = super::is_xhr(&req);
    if xhr {
        let (parts, body) = req.into_parts();
        let outcome = match crate::ctx::Ctx::build(&app, &parts).await {
            Ok(ctx) => all_courses_xhr(ctx, &parts).await,
            Err(e @ crate::ctx::CtxError::Unsupported(_)) => Err(Fallback::from(e)),
            Err(e) => return e.into_response(),
        };
        return match outcome {
            Ok(res) => res,
            Err(f) => crate::proxy::forward_parts(&app, parts, body, f.0).await,
        };
    }
    page::serve(app, req, all_courses_page).await
}

async fn all_courses_xhr(
    ctx: crate::ctx::Ctx,
    parts: &axum::http::request::Parts,
) -> Result<Response, Fallback> {
    let params = crate::api::Params::from_query(parts.uri.query().unwrap_or(""));
    let pool = ctx.app.db.default_pool();
    let root = canvas_db::accounts::layout(pool, ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let root_settings = canvas_policy::facts::Settings::parse(root.settings.as_deref());
    if !root_settings.truthy("enable_course_catalog") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { no_context: true, ..Default::default() }));
    }
    let (inner_html, link) = render_catalog_inner(
        pool,
        root.id,
        &params,
        ctx.login.is_some(),
        &root_settings,
        "en",
    )
    .await?;
    let mut res = (StatusCode::OK, inner_html).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if !link.is_empty() {
        if let Ok(v) = HeaderValue::from_str(&link) {
            h.insert(header::LINK, v);
        }
    }
    Ok(res)
}

async fn all_courses_page(mut req: Req) -> Result<Response, Fallback> {
    // `search#all_courses` skips `require_user`
    let logged_in = req.ctx.login.is_some();
    req.ctx.localized = true;
    let shell = if logged_in { Shell::load(&req).await? } else { Shell::load_anonymous(&req).await? };
    if !shell.root_settings.truthy("enable_course_catalog") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt { no_context: true, ..Default::default() }));
    }
    let l = shell.locale.as_str();
    let pool = req.ctx.app.db.default_pool();
    let (inner_html, link) = render_catalog_inner(
        pool,
        shell.root.id,
        &req.params,
        logged_in,
        &shell.root_settings,
        l,
    )
    .await?;
    let search = req.params.get("search").unwrap_or("");
    let public_only = req.params.has("public_only");
    let open_only = req.params.has("open_enrollment_only");
    let name_ph = html_escape(&crate::i18n::t(l, "search.all_courses.name", "Name", &[]));
    let search_lbl = html_escape(&crate::i18n::t(l, "search.all_courses.search", "Search", &[]));
    let pub_lbl = html_escape(&crate::i18n::t(l, "search.all_courses.public_only", "Public courses only", &[]));
    let open_lbl = html_escape(&crate::i18n::t(
        l,
        "search.all_courses.open_enrollment_only",
        "Open enrollment courses only",
        &[],
    ));
    let content = format!(
        "<h1>All Courses</h1>\n\
         <form id=\"course_filter\" action=\"/search/all_courses\" method=\"get\" class=\"all_courses_form\">\n\
         <input type=\"search\" class=\"ic-Input\" placeholder=\"{name_ph}\" aria-label=\"{search_lbl}\" name=\"search\" value=\"{}\" />\n\
         <div class=\"ic-Form-control ic-Form-control--checkbox\">\n\
           <input type=\"checkbox\" id=\"public_only\" name=\"public_only\"{} />\n\
           <label class=\"ic-Label\" for=\"public_only\">\n      {pub_lbl}\n    </label>\n\
         </div>\n\
         <div class=\"ic-Form-control ic-Form-control--checkbox\">\n\
           <input type=\"checkbox\" id=\"open_enrollment_only\" name=\"open_enrollment_only\"{} />\n\
           <label class=\"ic-Label\" for=\"open_enrollment_only\">\n      {open_lbl}\n    </label>\n\
         </div>\n\
         <button class=\"btn\" type=\"submit\">{search_lbl}</button>\n\
         </form>\n\
         <div id=\"catalog_content\">\n{inner_html}\n</div>",
        html_escape(search),
        if public_only { " checked" } else { "" },
        if open_only { " checked" } else { "" },
    );
    let page = Page {
        title: Some(crate::i18n::t(l, "search.all_courses.titles.all_courses", "All Courses", &[])),
        css_bundles: vec!["all_courses"],
        content,
        // the action never calls `js_env`
        js_env_from_view: true,
        ..Page::default()
    };
    let mut res = page::render(&req, &shell, page).await?;
    if !link.is_empty() {
        if let Ok(v) = HeaderValue::from_str(&link) {
            res.headers_mut().insert(header::LINK, v);
        }
    }
    Ok(res)
}

async fn render_catalog_inner(
    pool: &canvas_db::PgPool,
    root_id: i64,
    params: &crate::api::Params,
    logged_in: bool,
    root_settings: &canvas_policy::facts::Settings,
    locale: &str,
) -> Result<(String, String), Fallback> {
    let search = params.get("search");
    let public_only = params.has("public_only");
    let open_only = params.has("open_enrollment_only");
    let courses = inbox_store::catalog_courses(pool, root_id, search, public_only, open_only).await?;

    // Default per_page = 12 for HTML
    let per_page = params
        .get("per_page")
        .map_or(12i64, crate::api::paginate::ruby_to_i)
        .clamp(1, crate::api::paginate::MAX_PER_PAGE);
    let mut page = ApiPage::from_params(params, courses.len()).ok_or(Fallback::INVALID_PAGE)?;
    page.per_page = per_page;

    let base_url = "/search/all_courses/";
    let links = page.links(base_url, params);
    let prev_page = links.iter().find(|(r, _)| *r == "prev").map(|(_, u)| u.clone());
    let next_page = links.iter().find(|(r, _)| *r == "next").map(|(_, u)| u.clone());
    let link_header = page.link_header(base_url, params);

    let slice = page.slice(&courses);
    let self_enroll_allowed = matches!(
        root_settings.str("self_enrollment"),
        Some("any" | "manually_created")
    );

    const COLORS: &[&str] = &[
        "rgb(74,118,178)",
        "rgb(79,128,69)",
        "rgb(203,63,119)",
        "rgb(26,127,147)",
        "rgb(146,112,5)",
        "rgb(131,102,180)",
        "rgb(47,130,106)",
        "rgb(203,71,64)",
        "rgb(43,123,169)",
        "rgb(103,125,43)",
        "rgb(184,76,150)",
        "rgb(29,129,133)",
    ];

    let mut out = String::new();
    if !slice.is_empty() {
        out.push_str("<ul id=\"course_summaries\" class=\"clearfix\">\n");
        for (i, c) in slice.iter().enumerate() {
            let color = COLORS[i % COLORS.len()];
            let name = html_escape(c.name.as_deref().unwrap_or(""));
            let desc = html_escape(c.public_description.as_deref().unwrap_or(""));
            out.push_str(&format!(
                "  <li class=\"course_summary span3 border border-trbl\">\n\
                   <div class=\"course_text\">\n\
                     <h3 class=\"pad-box-mini border border-b\" style=\"background-color: {color}\">\n\
                       <a href=\"/courses/{}\">{name}</a>\n\
                     </h3>\n\
                     <p class=\"pad-box-mini\">{desc}</p>\n",
                c.id
            ));
            if logged_in
                && c.open_enrollment == Some(true)
                && c.self_enrollment == Some(true)
                && self_enroll_allowed
            {
                if let Some(code) = c.self_enrollment_code.as_deref() {
                    let raw_name = c.name.as_deref().unwrap_or("");
                    let join_aria = html_escape(&crate::i18n::t_inferred(
                        locale,
                        "Join %{course}",
                        &[("course", raw_name)],
                    ));
                    let join_lbl = html_escape(&crate::i18n::t(
                        locale,
                        "search.all_courses_inner.join_course",
                        "Join this Course",
                        &[],
                    ));
                    out.push_str(&format!(
                        "      <p>\n\
                                 <button class=\"btn course_enrollment_link\" aria-label=\"{join_aria}\" data-href=\"/enroll/{}\">\n\
                                   <i class=\"icon-user-add\"></i>\n\
                                   {join_lbl}\n\
                                 </button>\n\
                               </p>\n",
                        html_escape(code)
                    ));
                }
            }
            out.push_str("    </div>\n  </li>\n");
        }
        out.push_str("</ul>\n<div id=\"all_courses_dialog_mount\"></div>\n");
    } else {
        let none_lbl = html_escape(&crate::i18n::t(
            locale,
            "search.all_courses_inner.no_courses_found",
            "No courses found",
            &[],
        ));
        out.push_str(ALL_COURSES_DESERT_SVG);
        out.push_str(&format!(
            "\n    <h2 class=\"not_found__heading\">{none_lbl}</h2>\n  </div>\n"
        ));
    }
    if let Some(prev) = prev_page {
        let prev_lbl = html_escape(&crate::i18n::t(locale, "search.all_courses_inner.previous", "Previous", &[]));
        out.push_str(&format!(
            "<a class=\"pull-left\" id=\"previous-link\" href=\"{}\">{prev_lbl}</a>\n",
            html_escape(&prev)
        ));
    }
    if let Some(next) = next_page {
        let next_lbl = html_escape(&crate::i18n::t(locale, "search.all_courses_inner.next", "Next", &[]));
        out.push_str(&format!(
            "<a class=\"pull-right\" id=\"next-link\" href=\"{}\">{next_lbl}</a>\n",
            html_escape(&next)
        ));
    }
    Ok((out, link_header))
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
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

const ALL_COURSES_DESERT_SVG: &str = r##"  <div class="not_found">
    <svg
      viewBox="0 0 400 250"
      xmlns="http://www.w3.org/2000/svg"
      height="15.625rem"
      width="25rem"
    >
      <circle cx="300.4" cy="38.8" r="13.6" fill="#fdd089" />
      <path
        fill="#fbb03b"
        d="M300.4 53.4c-8.1 0-14.6-6.6-14.6-14.6s6.6-14.6 14.6-14.6S315 30.7 315 38.8s-6.6 14.6-14.6 14.6zm0-27.3c-7 0-12.6 5.7-12.6 12.6s5.7 12.6 12.6 12.6c7 0 12.6-5.7 12.6-12.6s-5.7-12.6-12.6-12.6z"
      />
      <path
        fill="#fbb03b"
        d="M300.4 62.5c-.6 0-1-.4-1-1v-9.1c0-.6.4-1 1-1s1 .4 1 1v9.1c0 .6-.5 1-1 1zM300.4 26.1c-.6 0-1-.4-1-1V16c0-.6.4-1 1-1s1 .4 1 1v9.1c0 .6-.5 1-1 1zM313.4 58.4c-.3 0-.6-.1-.8-.4l-5.2-7.5c-.3-.5-.2-1.1.2-1.4.5-.3 1.1-.2 1.4.2l5.2 7.5c.3.5.2 1.1-.2 1.4-.2.2-.4.2-.6.2zM292.5 28.6c-.3 0-.6-.1-.8-.4l-5.2-7.5c-.3-.5-.2-1.1.2-1.4.5-.3 1.1-.2 1.4.2l5.2 7.5c.3.5.2 1.1-.2 1.4-.2.1-.4.2-.6.2zM321.8 47.5c-.1 0-.2 0-.3-.1l-8.6-3.1c-.5-.2-.8-.8-.6-1.3.2-.5.8-.8 1.3-.6l8.6 3.1c.5.2.8.8.6 1.3-.2.5-.6.7-1 .7zM287.6 35.1c-.1 0-.2 0-.3-.1l-8.6-3.1c-.5-.2-.8-.8-.6-1.3.2-.5.8-.8 1.3-.6l8.6 3.1c.5.2.8.8.6 1.3-.3.4-.6.7-1 .7zM313.5 36.2c-.4 0-.8-.3-1-.7-.1-.5.2-1.1.7-1.2l8.8-2.4c.5-.1 1.1.2 1.2.7.1.5-.2 1.1-.7 1.2l-8.8 2.4h-.2zM278.4 45.7c-.4 0-.8-.3-1-.7-.1-.5.2-1.1.7-1.2l8.8-2.4c.5-.1 1.1.2 1.2.7.1.5-.2 1.1-.7 1.2l-8.8 2.4c-.1-.1-.1 0-.2 0zM309.1 29.3c-.2 0-.5-.1-.6-.2-.4-.4-.5-1-.1-1.4l5.9-7c.4-.4 1-.5 1.4-.1.4.4.5 1 .1 1.4l-5.9 7c-.2.2-.5.3-.8.3zM285.7 57.2c-.2 0-.5-.1-.6-.2-.4-.4-.5-1-.1-1.4l5.9-7c.4-.4 1-.5 1.4-.1.4.4.5 1 .1 1.4l-5.9 7c-.2.2-.5.3-.8.3z"
      />
      <path
        fill="#d4a082"
        d="M369.2 171.8l-9.9-6.1-9.2-3.7c-.2-.1-.3-.2-.4-.3l-3.6-3.6c-.2-.2-.4-.3-.6-.3l-3.1-.6c-.6-.1-1-.6-1-1.2v-35.3c0-.2-.1-.5-.2-.7l-2.1-3.2c-.2-.3-.6-.5-1-.5h-15.7c-1.1 0-2 .9-2 2v8c0 .7-.4 1.4-1 1.8-1.3.7-3-.2-3-1.8v-5.1c0-.3-.1-.6-.2-.9l-1.5-2.9c-.3-.7-1-1.1-1.8-1.1h-26.6c-.5 0-1 .2-1.3.5l-2.8 2.5c-.4.4-.7.9-.7 1.5v25.6c0 .7-.3 1.5-.9 1.9l-3.1 2.4-4.5 9-8.1 5-4.5.7c-.8.1-1.5.7-1.8 1.4l-2.2 4.9h112.8zM189.2 171.8l-4.4-8.4-14.3-4.2c-.4-.1-.7-.3-.9-.6l-8.2-10.4c-.2-.2-.4-.4-.7-.5l-11.6-5.4-4.7-2.9c-1.1-.7-1.8-1.9-1.8-3.2v-33.5c0-.4-.1-.7-.2-1.1l-1.4-4.8c-.5-1.6-1.9-2.7-3.6-2.7h-5.3c-1.4 0-2.7.8-3.4 2.1l-1.8 3.5c-.3.5-.4 1.1-.4 1.7v47.3h-4.3c-.8 0-1.5-.5-1.8-1.2l-4.6-11.7c-.6-1.4-2-2.4-3.5-2.4h-5.2c-1 0-1.9-.8-1.9-1.9v-37c0-.7-.2-1.4-.5-1.9l-5.6-9.3c-.7-1.1-1.9-1.8-3.2-1.8H51.4c-1 0-2 .4-2.7 1.1L45 86.3c-.7.7-1.1 1.7-1.1 2.7v67.2c0 .7-.4 1.3-1 1.7l-25.5 13.9h171.8z"
      />
      <path fill="#243038" d="M8.4 170.8h382v2H8.4z" />
      <path
        fill="#243038"
        d="M373.2 172.8H254.8l2.8-6.3c.5-1.1 1.4-1.8 2.6-2l4.3-.7 7.6-4.8 4.4-8.9 3.3-2.5c.3-.3.5-.7.5-1.1v-25.6c0-.9.4-1.7 1-2.2l2.8-2.5c.6-.5 1.3-.8 2-.8h26.6c1.1 0 2.2.6 2.7 1.7l1.5 2.9c.2.4.3.9.3 1.3v5.1c0 .5.3.8.5.9.1.1.5.3 1 0 .3-.2.5-.5.5-.9v-8c0-1.7 1.4-3 3-3H338c.7 0 1.4.4 1.8 1l2.1 3.2c.2.4.4.8.4 1.2V156c0 .1.1.2.2.2l3.1.6c.4.1.8.3 1.1.6l3.6 3.6 9.2 3.7 13.7 8.1zm-115.3-2h103.2l-2.2-4.1-9.2-3.7c-.3-.1-.5-.3-.7-.5l-3.6-3.6s-.1 0-.1-.1l-3.1-.6c-1-.2-1.8-1.1-1.8-2.2v-35.3-.1l-2.1-3.2c0-.1-.1-.1-.2-.1h-15.7c-.6 0-1 .5-1 1v8c0 1.1-.6 2.1-1.5 2.6h-.1c-.9.5-2.1.5-3 0-.9-.5-1.5-1.5-1.5-2.6v-5.1c0-.2 0-.3-.1-.5l-1.5-2.9c-.2-.3-.5-.6-.9-.6h-26.6c-.2 0-.5.1-.7.3l-2.8 2.5c-.2.2-.3.5-.3.8v25.6c0 1-.5 2.1-1.3 2.7l-2.9 2.3-4.5 9-8.5 5.3-4.7.8c-.5.1-.9.4-1.1.8l-1.5 3.5z"
      />
      <g>
        <path
          fill="#abc885"
          d="M342.5 129.5c3.4 0 6.1 2.7 6.1 6.1v11c0 3.4 4.4 6.8 9 8.6V98.3c0-3.4 2.7-6.1 6.1-6.1 3.4 0 6.1 2.7 6.1 6.1V142c4.6-1.8 9-5.2 9-8.6v-17.6c0-3.4 2.7-6.1 6.1-6.1 3.4 0 6.1 2.7 6.1 6.1v17.6c0 6.4-3.7 12.3-10.3 16.7-3.3 2.2-7.1 3.8-10.9 4.7V192h-12.1l-.1-23.9c-3.7-.9-7.6-2.5-10.9-4.7-6.7-4.4-10.3-10.3-10.3-16.7v-11c0-3.4 2.7-6.2 6.1-6.2z"
        />
        <path
          fill="#243038"
          d="M370.8 193h-14.1l-.1-24.2c-3.7-1-7.3-2.6-10.4-4.6-7-4.6-10.8-10.8-10.8-17.6v-11c0-3.9 3.2-7.1 7.1-7.1s7.1 3.2 7.1 7.1v11c0 2.7 3.4 5.4 7 7.1V98.3c0-3.9 3.2-7.1 7.1-7.1s7.1 3.2 7.1 7.1v42.2c3.6-1.7 7-4.4 7-7.1v-17.6c0-3.9 3.2-7.1 7.1-7.1s7.1 3.2 7.1 7.1v17.6c0 6.7-3.8 13-10.8 17.6-3.1 2-6.8 3.7-10.4 4.6V193zm-12.1-2h10.2v-36.9l.8-.2c3.7-.9 7.5-2.5 10.6-4.6 6.4-4.2 9.9-9.9 9.9-15.9v-17.6c0-2.8-2.3-5.1-5.1-5.1s-5.1 2.3-5.1 5.1v17.6c0 4.2-5.2 7.8-9.6 9.5l-1.4.5V98.3c0-2.8-2.3-5.1-5.1-5.1s-5.1 2.3-5.1 5.1v58.4l-1.4-.5c-4.4-1.8-9.6-5.3-9.6-9.5v-11c0-2.8-2.3-5.1-5.1-5.1s-5.1 2.3-5.1 5.1v11c0 6 3.5 11.7 9.9 15.9 3.1 2.1 6.9 3.7 10.6 4.6l.8.2-.2 23.6z"
        />
      </g>
      <g>
        <path
          fill="#243038"
          d="M125.4 231.6c-.4 0-.8-.2-.9-.6l-7.1-17.1 1.3-16.3 8.1-11.5 6.4-6.3c.4-.4 1-.4 1.4 0 .4.4.4 1 0 1.4l-6.4 6.2-7.6 10.9-1.2 15.3 6.9 16.7c.2.5 0 1.1-.5 1.3h-.4z"
        />
        <path
          fill="#243038"
          d="M127.5 187.8c-.5 0-.9-.3-1-.8-.1-.5.3-1.1.8-1.1l6-1c.5-.1 1.1.3 1.1.8.1.5-.3 1.1-.8 1.1l-6 1h-.1zM124 192.7c-.4 0-.7-.2-.9-.5l-2.2-4.2c-.3-.5-.1-1.1.4-1.4.5-.3 1.1-.1 1.4.4l2.2 4.2c.3.5.1 1.1-.4 1.4-.2 0-.3.1-.5.1zM119 207c-.2 0-.3 0-.5-.1-.5-.3-.6-.9-.4-1.4l5.2-8.8 4.5-2.5c.5-.3 1.1-.1 1.4.4.3.5.1 1.1-.4 1.4l-4 2.2-4.9 8.3c-.2.3-.6.5-.9.5z"
        />
        <path
          fill="#243038"
          d="M119.2 204.1c-.3 0-.7-.2-.9-.5l-3.8-6.2c-.3-.5-.1-1.1.3-1.4.5-.3 1.1-.1 1.4.3l3.8 6.2c.3.5.1 1.1-.3 1.4-.1.1-.3.2-.5.2zM127.5 201s0-.1 0 0l-4.8-.3c-.6 0-1-.5-.9-1.1s.5-1 1.1-.9l4.8.3c.6 0 1 .5.9 1.1-.1.4-.6.9-1.1.9zM122.7 225.1h-.2c-.5-.1-.9-.7-.7-1.2l4.1-15.9 8.6-11.7 9.6-6.1 6.9-2.7 2.9-5.3c.3-.5.9-.7 1.4-.4s.7.9.4 1.4l-3.3 5.9-7.5 2.9-9 5.7-8.1 11-4 15.5c-.3.6-.7.9-1.1.9zM119.6 217.7h-.2l-5-.9c-.5-.1-.9-.6-.8-1.2.1-.5.6-.9 1.2-.8l5 .9c.5.1.9.6.8 1.2-.1.5-.5.8-1 .8z"
        />
        <path
          fill="#243038"
          d="M145.1 233.8l-11.2-4.4-10.9-3c-.5-.1-.8-.7-.7-1.2.1-.5.7-.8 1.2-.7l11.1 3.1 10.5 4.1 10-4.1 8.6-4.3c.5-.2 1.1 0 1.3.5.2.5 0 1.1-.5 1.3l-8.7 4.3-10.7 4.4zM146.7 191.3c-.5 0-.9-.4-1-.9l-.4-4.6 4.3-5.5c.3-.4 1-.5 1.4-.2s.5 1 .2 1.4l-3.8 4.9.3 3.8c0 .5-.4 1-1 1.1zM136.6 197.1c-.5 0-1-.4-1-1v-5.3l2.8-5.4 2-3.6c.3-.5.9-.7 1.4-.4.5.3.7.9.4 1.4l-2 3.5-2.6 4.9v4.7c0 .7-.5 1.2-1 1.2zM125.9 212.6c-.3 0-.5-.1-.7-.3l-3.4-3.5c-.4-.4-.4-1 0-1.4.4-.4 1-.4 1.4 0l3.4 3.5c.4.4.4 1 0 1.4-.2.2-.4.3-.7.3zM124.4 218.6c-.3 0-.5-.1-.7-.3-.4-.4-.4-1 0-1.4l4.8-4.7 7.2-4 7.4-7.2c.4-.4 1-.4 1.4 0 .4.4.4 1 0 1.4l-7.7 7.5-7.2 4-4.5 4.4c-.2.2-.5.3-.7.3zM129.7 205.4c-.5 0-1-.4-1-1s.4-1 1-1l5.2-.1 2.7-2.7c.4-.4 1-.4 1.4 0 .4.4.4 1 0 1.4l-3.3 3.2-6 .2zM147.7 195.7l-5.9-2.2c-.5-.2-.8-.8-.6-1.3.2-.5.8-.8 1.3-.6l5.4 2 4.1-1c.5-.1 1.1.2 1.2.7.1.5-.2 1.1-.7 1.2l-4.8 1.2z"
        />
        <path
          fill="#243038"
          d="M145.7 224l-12.1-2-10-.3c-.6 0-1-.5-1-1s.5-1 1-1l10.2.3 11.6 1.9 12-4.7 6.1-7.3 5.2-5.6c.4-.4 1-.4 1.4 0 .4.4.4 1 0 1.4l-5.2 5.5-6.4 7.6-12.8 5.2z"
        />
        <path
          fill="#243038"
          d="M144.2 213.8l-7.9-.3-3.9-1.5c-.5-.2-.8-.8-.6-1.3.2-.5.8-.8 1.3-.6l3.6 1.4 6.4.2 4-6.3 3-6.8 6.8-4.4 2-4.1c.2-.5.8-.7 1.3-.5.5.2.7.8.5 1.3l-2.3 4.6-6.8 4.4-2.9 6.4-4.5 7.5z"
        />
        <path
          fill="#243038"
          d="M139.2 207.2c-.1 0-.3 0-.4-.1-.5-.2-.8-.8-.5-1.3l2.1-5.3 2.5-4.7c.3-.5.9-.7 1.4-.4.5.3.7.9.4 1.4l-2.4 4.6-2.1 5.2c-.2.4-.6.6-1 .6zM132.1 228.9c-.4 0-.7-.2-.9-.6-.2-.5 0-1.1.5-1.3l6.2-2.8 3.8 2.2c.5.3.6.9.4 1.4-.3.5-.9.6-1.4.4l-2.9-1.7-5.3 2.4h-.4zM153.9 230.2c-.1 0-.2 0-.4-.1-.5-.2-.8-.8-.6-1.3l1.8-4.5 6.1-3.4 2.9-4.1 3.7-2.3c.5-.3 1.1-.1 1.4.3.3.5.1 1.1-.3 1.4l-3.4 2.1-2.9 4.1-5.9 3.3-1.5 3.9c-.1.3-.5.6-.9.6z"
        />
        <path
          fill="#243038"
          d="M138.3 235.2c-.4 0-.8-.3-1-.7l-1.4-4.7c-.2-.5.1-1.1.7-1.2.5-.2 1.1.1 1.2.7l1.4 4.7c.2.5-.1 1.1-.7 1.2h-.2zM130.2 221.9c-.3 0-.5-.1-.7-.3-.4-.4-.4-1 0-1.4l3.7-3.6 8.2 1.1 5.9-1.8 3.7-1.6 4-6 3.8-9.2 4.4-2.9 3.9.7c.5.1.9.6.8 1.2s-.6.9-1.2.8l-3.2-.6-3.2 2.1-3.7 8.9-4.4 6.6-4.4 1.9-6.4 2-7.7-1.1-3 2.9c0 .2-.3.3-.5.3z"
        />
        <path
          fill="#243038"
          d="M148 207c-.5 0-.9-.4-1-.9-.1-.5.3-1 .9-1.1l2.6-.3 3.6-3.5c.4-.4 1-.4 1.4 0 .4.4.4 1 0 1.4l-4.1 4-3.3.4h-.1zM147.6 217.8h-.2c-.5-.1-.9-.6-.8-1.2l1-5.3 3.8-3.7c.4-.4 1-.4 1.4 0 .4.4.4 1 0 1.4l-3.3 3.2-.8 4.7c-.2.6-.6.9-1.1.9zM156.5 208.2c-.5 0-.9-.3-1-.8-.1-.5.3-1.1.8-1.2l3.5-.6 3.1-3 3.4.2c.6 0 1 .5.9 1.1 0 .6-.5 1-1.1.9l-2.5-.1-2.9 2.9-4.2.7c.1-.1.1-.1 0-.1zM149.8 227.1c-.2 0-.4-.1-.6-.2l-4.2-3.2c-.4-.3-.5-1-.2-1.4.3-.4 1-.5 1.4-.2l4.2 3.2c.4.3.5 1 .2 1.4-.2.3-.5.4-.8.4zM155.9 219.8h-.3c-.5-.2-.8-.7-.6-1.3l1.2-3.7 2.5-4.9c.2-.5.8-.7 1.3-.4.5.2.7.8.4 1.3l-2.4 4.9-1.1 3.5c-.1.4-.5.6-1 .6zM169.4 212.1h-.1l-5.1-.6c-.5-.1-.9-.6-.9-1.1.1-.5.6-.9 1.1-.9l5.1.6c.5.1.9.6.9 1.1-.1.5-.5.9-1 .9z"
        />
      </g>
      <path
        fill="#243038"
        d="M190.9 172.8H13.4l29-15.8c.3-.2.5-.5.5-.8V89c0-1.3.5-2.5 1.4-3.4l3.8-3.8c.9-.9 2.1-1.4 3.4-1.4H96c1.7 0 3.2.9 4.1 2.3l5.6 9.3c.4.7.7 1.6.7 2.5v36.8c0 .5.4.9.9.9h5.2c2 0 3.7 1.2 4.4 3l4.6 11.7c.1.3.5.6.8.6h3.3v-46.3c0-.7.2-1.5.5-2.1l1.8-3.5c.8-1.6 2.4-2.6 4.3-2.6h5.3c2.1 0 4 1.4 4.6 3.4l1.4 4.8c.1.4.2.9.2 1.4V136c0 1 .5 1.8 1.3 2.3l4.6 2.9 11.6 5.4c.4.2.8.5 1 .8l8.2 10.4c.1.1.3.2.4.3l14.7 4.4 5.4 10.3zm-169.6-2h166.3l-3.5-6.6-13.9-4.1c-.6-.2-1.1-.5-1.4-1l-8.2-10.4-.3-.3-11.7-5.5-4.7-2.9c-1.4-.9-2.2-2.4-2.2-4v-33.5c0-.3 0-.5-.1-.8l-1.4-4.8c-.4-1.2-1.4-2-2.6-2h-5.3c-1.1 0-2 .6-2.5 1.5l-1.8 3.5c-.2.4-.3.8-.3 1.2v48.3h-5.3c-1.2 0-2.2-.7-2.7-1.8L115 136c-.4-1.1-1.4-1.8-2.6-1.8h-5.2c-1.6 0-2.9-1.3-2.9-2.9V94.5c0-.5-.1-1-.4-1.4l-5.6-9.3c-.5-.8-1.4-1.3-2.4-1.3H51.4c-.7 0-1.4.3-2 .8l-3.8 3.8c-.5.5-.8 1.2-.8 2v67.2c0 1.1-.6 2-1.5 2.5l-22 12z"
      />
      <g>
        <path
          fill="#abc885"
          d="M241 91.3c-5.7 0-10.3 4.6-10.3 10.3V120c0 5.7-7.4 11.4-15 14.4V39c0-5.7-4.6-10.3-10.3-10.3s-10.3 4.6-10.3 10.3v73.3c-7.7-3-15-8.7-15-14.4V68.4c0-5.7-4.6-10.3-10.3-10.3-5.7 0-10.3 4.6-10.3 10.3v29.4c0 10.7 6.2 20.7 17.3 28 5.5 3.6 12 6.4 18.2 7.9V196h20.4l.2-40.1c6.3-1.5 12.7-4.2 18.2-7.9 11.2-7.4 17.3-17.3 17.3-28v-18.4c.2-5.7-4.4-10.3-10.1-10.3z"
        />
        <path
          fill="#243038"
          d="M216.6 197h-22.4v-62.4c-6.2-1.6-12.5-4.4-17.8-7.8-11.5-7.6-17.8-17.8-17.8-28.9V68.4c0-6.2 5.1-11.3 11.3-11.3s11.3 5.1 11.3 11.3v29.4c0 5 6.5 10 13 12.9V39c0-6.2 5.1-11.3 11.3-11.3s11.3 5.1 11.3 11.3v93.9c6.5-2.9 13-7.9 13-12.9v-18.4c0-6.2 5.1-11.3 11.3-11.3s11.3 5.1 11.3 11.3V120c0 11.1-6.3 21.3-17.8 28.9-5.3 3.5-11.5 6.2-17.8 7.8l-.2 40.3zm-20.4-2h18.4l.2-39.9.8-.2c6.3-1.5 12.6-4.3 17.9-7.7 10.9-7.2 16.9-16.8 16.9-27.2v-18.4c0-5.1-4.2-9.3-9.3-9.3-5.1 0-9.3 4.2-9.3 9.3V120c0 6.3-7.9 12.3-15.7 15.4l-1.4.5V39c0-5.1-4.2-9.3-9.3-9.3-5.1 0-9.3 4.2-9.3 9.3v74.8l-1.4-.5c-7.8-3.1-15.7-9-15.7-15.4V68.4c0-5.1-4.2-9.3-9.3-9.3s-9.3 4.2-9.3 9.3v29.4c0 10.4 6 20 16.9 27.2 5.3 3.5 11.6 6.2 17.9 7.7l.8.2V195z"
        />
      </g>
    </svg>"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruby_base64_wraps_at_60_with_trailing_newline() {
        let input = "0123456789abcdef0123456789abcdef01234567jamDN74lLSmfnmo74Hb6snyBnmc6q";
        let encoded = ruby_base64_encode64(input.as_bytes());
        let lines: Vec<&str> = encoded.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), 60);
        assert!(encoded.ends_with('\n'));
    }
}
