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
    page::serve(app, req, inbox_index_page).await
}

async fn inbox_index_page(req: Req) -> Result<Response, Fallback> {
    if let Some(scope) = req.params.get("redirect_scope") {
        let loc = format!("/conversations?scope={}", crate::api::params::cgi_escape(scope));
        let mut res = (StatusCode::FOUND, "").into_response();
        res.headers_mut().insert(
            header::LOCATION,
            HeaderValue::from_str(&loc).map_err(|_| Fallback("redirect location"))?,
        );
        return Ok(res);
    }

    // `conversations#index` ignores `embed`
    let shell = Shell::load_allow_embed(&req).await?;
    // reject_student_view_student
    if shell.fake_student() {
        return Err(Fallback("student view user"));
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
    let sa_target = Target::load(&fenv, ContextRef::Account(site_admin_id))
        .await?
        .ok_or(Fallback("site_admin flag target"))?;
    let root_target = Target::load(&fenv, ContextRef::Account(root_id))
        .await?
        .ok_or(Fallback("root flag target"))?;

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
            translation_languages()
        } else {
            json!([])
        },
    );
    env.insert("inbox_translation_enabled".into(), json!(translate_inbox_messages));
    env.insert("cedar_translation".into(), json!(true));

    let page = Page {
        title: Some("Inbox".into()),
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
fn translation_languages() -> Value {
    json!([
        { "id": "ca", "name": "Catalan", "translated_to_name": "Translated to Catalan" },
        { "id": "zh-Hans", "name": "Chinese (Simplified)", "translated_to_name": "Translated to Chinese (Simplified)" },
        { "id": "nl", "name": "Dutch", "translated_to_name": "Translated to Dutch" },
        { "id": "en", "name": "English", "translated_to_name": "Translated to English" },
        { "id": "fr", "name": "French", "translated_to_name": "Translated to French" },
        { "id": "de", "name": "German", "translated_to_name": "Translated to German" },
        { "id": "pt-BR", "name": "Portuguese (Brazil)", "translated_to_name": "Translated to Portuguese (Brazil)" },
        { "id": "ru", "name": "Russian", "translated_to_name": "Translated to Russian" },
        { "id": "es", "name": "Spanish", "translated_to_name": "Translated to Spanish" },
        { "id": "sv", "name": "Swedish", "translated_to_name": "Translated to Swedish" },
    ])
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
            Err(crate::ctx::CtxError::Unsupported(what)) => Err(Fallback(what)),
            Err(e) => return e.into_response(),
        };
        return match outcome {
            Ok(res) => res,
            Err(Fallback(why)) => crate::proxy::forward_parts(&app, parts, body, why).await,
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
        .ok_or(Fallback("root account row"))?;
    let root_settings = canvas_policy::facts::Settings::parse(root.settings.as_deref());
    if !root_settings.truthy("enable_course_catalog") {
        return Err(Fallback("course catalog disabled (unauthorized)"));
    }
    let (inner_html, link) = render_catalog_inner(
        pool,
        root.id,
        &params,
        ctx.login.is_some(),
        &root_settings,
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

async fn all_courses_page(req: Req) -> Result<Response, Fallback> {
    // `search#all_courses` skips `require_user`
    let logged_in = req.ctx.login.is_some();
    let shell = if logged_in { Shell::load(&req).await? } else { Shell::load_anonymous(&req).await? };
    if !shell.root_settings.truthy("enable_course_catalog") {
        return Err(Fallback("course catalog disabled (unauthorized)"));
    }
    let pool = req.ctx.app.db.default_pool();
    let (inner_html, link) = render_catalog_inner(
        pool,
        shell.root.id,
        &req.params,
        logged_in,
        &shell.root_settings,
    )
    .await?;
    let search = req.params.get("search").unwrap_or("");
    let public_only = req.params.has("public_only");
    let open_only = req.params.has("open_enrollment_only");
    let content = format!(
        "<h1>All Courses</h1>\n\
         <form id=\"course_filter\" action=\"/search/all_courses\" method=\"get\" class=\"all_courses_form\">\n\
         <input type=\"search\" class=\"ic-Input\" placeholder=\"Name\" aria-label=\"Search\" name=\"search\" value=\"{}\" />\n\
         <div class=\"ic-Form-control ic-Form-control--checkbox\">\n\
           <input type=\"checkbox\" id=\"public_only\" name=\"public_only\"{} />\n\
           <label class=\"ic-Label\" for=\"public_only\">\n      Public courses only\n    </label>\n\
         </div>\n\
         <div class=\"ic-Form-control ic-Form-control--checkbox\">\n\
           <input type=\"checkbox\" id=\"open_enrollment_only\" name=\"open_enrollment_only\"{} />\n\
           <label class=\"ic-Label\" for=\"open_enrollment_only\">\n      Open enrollment courses only\n    </label>\n\
         </div>\n\
         <button class=\"btn\" type=\"submit\">Search</button>\n\
         </form>\n\
         <div id=\"catalog_content\">\n{inner_html}\n</div>",
        html_escape(search),
        if public_only { " checked" } else { "" },
        if open_only { " checked" } else { "" },
    );
    let page = Page {
        title: Some("All Courses".into()),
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
    let mut page = ApiPage::from_params(params, courses.len()).ok_or(Fallback("invalid page"))?;
    page.per_page = per_page;

    let base_url = "/search/all_courses/";
    let links = page.links(base_url, params);
    let prev_page = links.iter().find(|(r, _)| *r == "prev").map(|(_, u)| u.clone());
    let next_page = links.iter().find(|(r, _)| *r == "next").map(|(_, u)| u.clone());
    let link_header = page.link_header(base_url, params);

    let slice = page.slice(&courses);
    let self_enroll_allowed = root_settings.truthy("open_registration")
        || root_settings.not_false("self_enrollment");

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
                    out.push_str(&format!(
                        "      <p>\n\
                                 <button class=\"btn course_enrollment_link\" aria-label=\"Join {name}\" data-href=\"/enroll/{}\">\n\
                                   <i class=\"icon-user-add\"></i>\n\
                                   Join this Course\n\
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
        out.push_str(
            "<div class=\"not_found\">\n  <h2 class=\"not_found__heading\">No courses found</h2>\n</div>\n",
        );
    }
    if let Some(prev) = prev_page {
        out.push_str(&format!(
            "<a class=\"pull-left\" id=\"previous-link\" href=\"{}\">Previous</a>\n",
            html_escape(&prev)
        ));
    }
    if let Some(next) = next_page {
        out.push_str(&format!(
            "<a class=\"pull-right\" id=\"next-link\" href=\"{}\">Next</a>\n",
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
