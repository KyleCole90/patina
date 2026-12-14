//! Remaining `ContextController` actions:
//! - `POST /object_snippet` (`context#object_snippet`)
//! - `GET  /groups/:group_id/users/:id` (`context#roster_user`, Group branch)
//! - `GET  /courses/:course_id/users/:user_id/usage` (`context#roster_user_usage`)
//! - `GET  /groups/:group_id/users/:user_id/usage` (`context#roster_user_usage`)

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_db::courses_rows as cdb;
use canvas_db::undelete_rows::{self as udb, AssetUserAccessRow};
use canvas_flags::Env as FlagEnv;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use chrono::{Datelike, NaiveDateTime};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, Call, Fallback, Page as ApiPage};
use crate::page::nav::Crumb;
use crate::page::{self, CourseShell, GroupShell, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;
use crate::redirect::html_escape;
use crate::routes::auth::login_redirect::no_cache;
use crate::routes::lti::crypto::hmac_sha1_hex;
use crate::routes::courses::{roster_user, Perm, accept_language, english, unauthorized};

fn is_xhr(req: &Request) -> bool {
    req.headers()
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"))
}

fn wants_json(req: &Request) -> bool {
    req.uri().path().ends_with(".json")
        || crate::api::format::negotiated_accept(req.headers()).is_some_and(|a| a.contains("application/json"))
        || is_xhr(req)
}

fn finish_web(res: Response, xhr: bool) -> Response {
    if xhr { res } else { no_cache(res) }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ============================================================================
// POST /object_snippet (`ContextController#object_snippet`)
// ============================================================================

pub async fn object_snippet(State(app): State<AppState>, req: Request) -> Response {
    let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let https = req.headers().get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https");
    api::serve(app, req, move |call| object_snippet_action(call, host, https)).await
}

/// `config/domain.yml`'s section for the Rails env (`ConfigFile.load("domain")`):
/// its `domain` and `files_domain`, read once.
pub(crate) fn domain_config(test_mode: bool) -> &'static (Option<String>, Option<String>) {
    static CFG: std::sync::OnceLock<(Option<String>, Option<String>)> = std::sync::OnceLock::new();
    CFG.get_or_init(|| {
        let root = std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into());
        let text = std::fs::read_to_string(std::path::Path::new(&root).join("config/domain.yml")).unwrap_or_default();
        let doc = yaml_rust2::YamlLoader::load_from_str(&text).ok().and_then(|d| d.into_iter().next());
        let env = crate::dynamic_settings::rails_env(test_mode);
        let get = |k: &str| {
            let v = &doc.as_ref()?[env.as_str()][k];
            match v {
                yaml_rust2::Yaml::String(s) => Some(s.clone()),
                yaml_rust2::Yaml::Integer(i) => Some(i.to_string()),
                yaml_rust2::Yaml::Real(r) => Some(r.clone()),
                _ => None,
            }
        };
        (get("domain"), get("files_domain"))
    })
}

/// `HostUrl.has_file_host? && !HostUrl.is_file_host?(host_with_port)`.
fn off_the_file_host(test_mode: bool, host_with_port: &str) -> bool {
    let (domain, files_domain) = domain_config(test_mode);
    // `default_host`: domain.yml's domain, else `RAILS_HOST_WITH_PORT`
    let default_host = domain.clone().or_else(|| std::env::var("RAILS_HOST_WITH_PORT").ok());
    let file_host = files_domain.clone().or_else(|| default_host.clone());
    default_host != file_host && file_host.as_deref() != Some(host_with_port)
}

/// Ruby's `Base64.decode64` (`unpack1("m")`): skips any byte outside the
/// alphabet, stops at a `=` in a group's third or fourth slot, and keeps a
/// trailing partial group's whole bytes.
fn decode64(s: &str) -> Vec<u8> {
    let val = |b: u8| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut n) = (0u32, 0);
    for &b in s.as_bytes() {
        if b == b'=' && n >= 2 {
            break;
        }
        let Some(v) = val(b) else { continue };
        acc = (acc << 6) | u32::from(v);
        n += 1;
        if n == 4 {
            out.extend_from_slice(&[(acc >> 16) as u8, (acc >> 8) as u8, acc as u8]);
            acc = 0;
            n = 0;
        }
    }
    match n {
        2 => out.push((acc >> 4) as u8),
        3 => out.extend_from_slice(&[(acc >> 10) as u8, (acc >> 2) as u8]),
        _ => {}
    }
    out
}

async fn object_snippet_action(call: Call, host: String, https: bool) -> Result<Response, Fallback> {
    // nothing writes a session nobody brought, so Rails logs no session id
    if call.ctx.login.is_none() && call.ctx.session_cookie.is_none() {
        if let Some(rc) = &call.ctx.request_context {
            rc.forget_session_id();
        }
    }
    let default_port = if https { ":443" } else { ":80" };
    let host_with_port = host.strip_suffix(default_port).unwrap_or(&host);
    if off_the_file_host(call.ctx.app.test_mode, host_with_port) {
        // `head :bad_request`
        let mut res = (StatusCode::BAD_REQUEST, "").into_response();
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
        return Ok(no_cache(res));
    }
    let snippet_raw = call.params.get("object_data").unwrap_or("");
    let sig = call.params.get("s").unwrap_or("");
    let keys = &call.ctx.app.encryption_keys;
    let valid = !sig.is_empty()
        && keys
            .iter()
            .any(|k| constant_time_eq(sig.as_bytes(), hmac_sha1_hex(snippet_raw, k).as_bytes()));
    if !valid {
        let mut res = (StatusCode::BAD_REQUEST, "").into_response();
        res.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html"));
        return Ok(no_cache(res));
    }
    // the view writes the decoded bytes as they are (an ASCII-8BIT string)
    let mut body = b"\n<!DOCTYPE html>\n<html>\n<head>\n</head>\n<body style=\"margin:0;padding:0;\">\n".to_vec();
    body.extend_from_slice(&decode64(snippet_raw));
    body.extend_from_slice(b"\n</body>\n</html>\n");
    let mut res = (StatusCode::OK, body).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    res.headers_mut()
        .insert("x-xss-protection", HeaderValue::from_static("0"));
    Ok(no_cache(res))
}

// ============================================================================
// GET /groups/:group_id/users/:id (`ContextController#roster_user`, Group branch)
// ============================================================================

pub async fn group_roster_user(
    State(app): State<AppState>,
    Path((group_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        group_roster_user_page(req, group_id, user_id, headers)
    })
    .await
}

fn redirect_with_flash(
    req: &Req,
    headers: &HeaderMap,
    loc: &str,
    msg: &str,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    let val = SessionVal::Str(msg.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8);
    sess.set(
        "flash",
        marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            ("flashes", marshal_hash(vec![("error", val)])),
        ]),
    );
    let cookie = sess.to_set_cookie(key, now);
    let mut res = crate::routes::modules::redirect_302(loc, true)?;
    res.headers_mut().append(header::SET_COOKIE, cookie);
    Ok(res)
}

async fn group_roster_user_page(
    mut req: Req,
    raw_group: String,
    raw_user: String,
    headers: HeaderMap,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let Some(gid) = crate::api::find::group_id(&req.ctx, &raw_group).await? else {
        return page::error_pages::not_found_page(&req, &headers, None).await;
    };
    let ctx = GroupShell::load(
        &req,
        &shell,
        gid,
        &["read_roster", "send_messages", "read_reports"],
    )
    .await?;
    if !ctx.can("read_roster") {
        let public = ctx
            .group
            .is_public
            .unwrap_or(false)
            .then(|| ctx.group.name.clone().unwrap_or_default());
        let wrap = Box::new(move |p| Page {
            js_env_from_view: true,
            ..ctx.page(p)
        });
        return crate::routes::groups_collab::pages::render_unauthorized_page(
            &req,
            &shell,
            &headers,
            wrap,
            public.as_deref(),
            None,
            false,
        )
        .await;
    }

    // `raise ActiveRecord::RecordNotFound unless Api::ID_REGEX.match?(params[:id])`
    if raw_user.is_empty() || raw_user.len() > 19 || !raw_user.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Fallback::not_found_at(page::error_pages::ErrorAt::new("Group", gid, None)));
    }
    let target: i64 = raw_user.parse().map_err(|_| {
        Fallback::raised(
            "ActiveModel::RangeError",
            format!("{raw_user} is out of range for ActiveModel::Type::Integer with limit 8 bytes"),
        )
    })?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let base = req.base_url();
    let root_settings = Settings::parse(shell.root.settings.as_deref());
    let profiles = root_settings.truthy("enable_profiles");

    let l = shell.locale.as_str();
    let Some(_membership_id) = udb::group_active_membership_id(pool, gid, target).await? else {
        let msg = crate::i18n::t(
            l,
            "context.no_user.group",
            "That user does not exist or is not currently a member of this group",
            &[],
        );
        return redirect_with_flash(
            &req,
            &headers,
            &format!("{base}/groups/{gid}/users"),
            &msg,
        );
    };
    let facts = udb::group_roster_user_facts(pool, gid, me, target, shell.root.id).await?;
    let Some(mut user) = cdb::roster_user_row(pool, target).await? else {
        let msg = crate::i18n::t(l, "context.no_user.group",
            "That user does not exist or is not currently a member of this group", &[]);
        return redirect_with_flash(&req, &headers, &format!("{base}/groups/{gid}/users"), &msg);
    };
    user.pronouns = roster_user::translate_pronouns(l, user.pronouns.as_deref(), root_settings.truthy("can_add_pronouns"));
    // Target user rights
    let p_facts = load(
        pool,
        &Scope {
            users: vec![UserId(me), UserId(target)],
            accounts: vec![AccountId(shell.root.id), AccountId(shell.site_admin)],
            courses: vec![],
        },
    )
    .await?;
    let Some(tu) = p_facts.users.get(&UserId(target)) else {
        return Err(Fallback::not_found_at(page::error_pages::ErrorAt::new("Group", gid, None)));
    };
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let [read_profile, remove_avatar, view_stats, gen_pairing, view_tokens] =
        PolicyFlags::new(&req.ctx.app.flags)
            .settle(&fenv, |flags| {
                let p = Policy::new(&p_facts, flags, now);
                let g = |r: &str| p.grants(tu, Some(UserId(me)), r);
                [
                    g("read_profile"),
                    g("remove_avatar"),
                    g("view_statistics"),
                    g("generate_observer_pairing_code"),
                    g("view_user_generated_access_tokens"),
                ]
            })
            .await?;
    let reported = req.ctx.session.as_ref().is_some_and(|s| s.reported_avatars.contains(&target));
    let show_messages = if read_profile && profiles {
        let site = canvas_flags::Target::existing(&fenv, canvas_db::feature_flags::ContextRef::Account(shell.site_admin)).await?;
        fenv.feature_enabled(&site, "show_recent_messages_on_new_roster_user_page").await?
    } else {
        read_profile
    };
    let messages = if show_messages && facts.target_has_entries {
        super::messages::recent(&req, &shell, &ctx, &user, reported && !remove_avatar).await?
    } else { String::new() };

    let name = user.name.clone().unwrap_or_default();
    let short_name = user.short_name.clone().or(user.name.clone()).unwrap_or_default();
    let gname = ctx.group.name.clone().unwrap_or_default();
    let msg_ctx = match &ctx.parent_course {
        Some(pc) => format!("course_{}", pc.id),
        None => format!("group_{gid}"),
    };
    let pairing = gen_pairing && facts.target_has_student_enrollment && facts.root_self_registration;

    let title_name = match &user.pronouns {
        Some(p) => format!("{short_name} ({p})"),
        None => short_name.clone(),
    };
    let crumb = if profiles { &short_name } else { &title_name };
    let mut own_profile = None;
    let mut js_bundles = vec!["user_name", "context_roster_user"];
    let mut css_bundles = vec!["roster_user", "pairing_code"];
    let (right, content) = if profiles {
        js_bundles.push("profile_show");
        css_bundles.extend(["profile_show", "tinymce"]);
        let mut right = String::from("<div id=\"right_nav\">\n");
        if view_stats {
            let label = html_escape(&crate::i18n::t(l, "context.new_roster_user.links.user_account_details", "User Account Details", &[]));
            right.push_str(&format!("<a href=\"/users/{target}\" class=\"btn button-sidebar-wide\">\n<i class=\"icon-user\" aria-hidden=\"true\"></i>\n{label}\n</a>\n"));
        }
        if pairing { right.push_str("<div id=\"pairing-code\"></div>\n"); }
        right.push_str(&format!("</div>\n<a href=\"/about/{me}\" class=\"profile_url\" style=\"display: none;\">&nbsp;</a>\n"));
        let avatar = roster_user::profile_avatar(&req, &shell, &user, &short_name, reported).await?;
        let mut content = roster_user::profile_main(ctx.parent_course.as_ref().map(|c| c.id), &req, &shell, target, avatar.as_deref(), &mut own_profile).await?;
        if show_messages {
            let title = html_escape(&crate::i18n::t(l, "context.new_roster_user.legends.recent_messages", "Recent Messages", &[]));
            let empty = html_escape(&crate::i18n::t(l, "context.new_roster_user.no_messages", "No Messages", &[]));
            let empty = if messages.is_empty() { &empty } else { &messages };
            content.push_str(&format!("<div class=\"more_user_information\">\n<fieldset>\n<legend>\n<h4 class=\"profileHeader\">\n{title}\n</h4>\n</legend>\n{empty}\n</fieldset>\n</div>\n"));
        }
        (right, content)
    } else {
        let more_about = html_escape(&crate::i18n::t(
            l,
            "context.roster_user.links.more_about_this_user",
            "More About This User",
            &[],
        ));
        let mut right = format!(
            "<h2>{more_about}</h2>\n<div class=\"page-action-list rs-margin-bottom\" id=\"right_nav\">\n"
        );
        if ctx.can("send_messages") {
            let send_msg = html_escape(&crate::i18n::t(
                l,
                "context.roster_user.links.message_user",
                "Send Message",
                &[],
            ));
            right.push_str(&format!(
                "<a href=\"/conversations?context_id={msg_ctx}&amp;user_id={target}&amp;user_name={}\">\n<i class=\"icon-email\" aria-hidden=\"true\"></i>\n{send_msg}\n</a>\n",
                html_escape(&name)
            ));
        }
        if ctx.can("read_reports") {
            let access_rep = html_escape(&crate::i18n::t(
                l,
                "context.roster_user.links.access_report",
                "Access Report",
                &[],
            ));
            right.push_str(&format!(
                "<a href=\"/groups/{gid}/users/{target}/usage\">\n<i class=\"icon-clock\" aria-hidden=\"true\"></i>\n{access_rep}\n</a>\n"
            ));
        }
        if view_stats {
            let label = html_escape(&crate::i18n::t(l, "context.roster_user.links.user_account_details", "User Account Details", &[]));
            right.push_str(&format!(
                "<a href=\"/users/{target}\">\n<i class=\"icon-user\" aria-hidden=\"true\"></i>\n{label}\n</a>\n"
            ));
        }
        if pairing {
            right.push_str("<div id=\"pairing-code\"></div>\n");
        }
        let reg_svc = html_escape(&crate::i18n::t(
            l,
            "context.roster_user.headings.user_services",
            "Registered Web Services",
            &[],
        ));
        // GroupMembership grants no read_services. Services affect only the
        // hidden-services text and the owner's help paragraph.
        let mut services = false;
        if facts.any_user_services {
            for svc in canvas_db::users_rows::list_user_services(pool, target, None, false).await? {
                let name = svc.service.as_str();
                if !page::root_service_enabled(shell.root.allowed_services.as_deref(), name) {
                    continue;
                }
                services = match name {
                    "google_drive" | "diigo" => canvas_db::submissions_rows::plugin_setting_enabled(pool, name).await?,
                    "google_docs_previews" | "avatars" | "account_survey_notifications" => true,
                    _ => false,
                };
                if services { break; }
            }
        }
        let no_svc = if services {
            html_escape(&crate::i18n::t(l, "context.roster_user.services_not_visible",
                "%{user}'s registered services are not visible to you at this time.", &[("user", &short_name)]))
        } else { html_escape(&crate::i18n::t(
            l,
            "context.roster_user.no_services",
            "%{user} hasn't linked any external services to their account yet.",
            &[("user", &short_name)],
        )) };
        right.push_str(&format!(
            "</div>\n<a href=\"/about/{me}\" class=\"profile_url\" style=\"display: none;\">&nbsp;</a>\n<h2>{reg_svc}</h2>\n<div>\n<p>\n{no_svc}\n</p>\n"
        ));
        if me == target && !services {
            let help_svc = html_escape(&crate::i18n::t(
                l,
                "context.roster_user.help.services",
                "You haven't linked your user profile to any external services. You can link your Canvas account to services like X.com. This will make it easier for fellow course and group members to link up with you outside of class.",
                &[],
            ));
            let link_svc = html_escape(&crate::i18n::t(
                l,
                "context.roster_user.links.link_services",
                "Link web services to my account",
                &[],
            ));
            right.push_str(&format!(
                "<p>\n{help_svc}\n</p>\n<p>\n<a href=\"/about/{me}#registered_web_services\" class=\"btn btn-primary\"><i class=\"icon-link\"></i> {link_svc}</a>\n</p>\n"
            ));
        } else if me == target && !canvas_db::users_rows::find_user_for_profile_settings(pool, target).await?
            .is_some_and(|u| u.show_user_services == Some(true)) {
            let help = html_escape(&crate::i18n::t(l, "context.roster_user.help.list_services",
                "You haven't enabled your list of registered services. Enabling this list will let fellow course and group members more easily link up with you outside of class.", &[]));
            let label = html_escape(&crate::i18n::t(l, "context.roster_user.labels.public_list_services",
                "Let fellow course/group members see which services I've linked to my profile", &[]));
            right.push_str(&format!(r#"<p>{help}</p>
    <p><input type="checkbox" id="show_user_services" class="show_user_services_checkbox"/><label for="show_user_services">{label}</label></p>"#));
        }
        right.push_str("</div>\n");

        let pronouns = user.pronouns.as_ref().map(|p| format!("<i>({})</i>", html_escape(p))).unwrap_or_default();
        let mut content = format!("<h1>{} {pronouns}</h1>\n", html_escape(&name));
        if shell.avatars_enabled {
            let (url, alt) = if reported && !remove_avatar {
                ("/images/messages/avatar-50.png".to_owned(), String::new())
            } else {
                (roster_user::avatar_url(&req, &shell, &user).await?, short_name.clone())
            };
            content.push_str(&format!(r#"<div style="margin-bottom: 20px;">
    <span class="fs-exclude avatar " style="background-image: url({})"><span class="screenreader-only">{}</span></span>
    "#, html_escape(&url), html_escape(&alt)));
            if remove_avatar {
                let label = html_escape(&crate::i18n::t(l, "context.roster_user.links.remove_avatar", "Remove avatar picture", &[]));
                content.push_str(&format!(r##"<a href="#" class="remove_avatar_picture_link">{label}</a>"##));
            } else if !reported {
                let label = html_escape(&crate::i18n::t(l, "context.roster_user.links.report_avatar", "Report inappropriate picture", &[]));
                content.push_str(&format!(r#"<a href="{base}/images/users/{target}/report" class="report_avatar_picture_link">{label}</a>"#));
            }
            content.push_str("\n</div>\n");
        }
        if view_tokens {
            let tok_lbl = html_escape(&crate::i18n::t(
                l,
                "context.roster_user.access_tokens",
                "Access Tokens",
                &[],
            ));
            content.push_str(&format!(
                "<fieldset id=\"access_tokens\">\n<legend>{tok_lbl}</legend>\n<div id=\"user_access_tokens_react_mount_point\"></div>\n</fieldset>\n"
            ));
        }
        if show_messages {
            let recent_lbl = html_escape(&crate::i18n::t(
                l,
                "context.roster_user.headings.recent_messages",
                "Recent Messages",
                &[],
            ));
            let no_msgs = html_escape(&crate::i18n::t(
                l,
                "context.roster_user.no_messages",
                "No Messages",
                &[],
            ));
            let no_msgs = if messages.is_empty() { &no_msgs } else { &messages };
            content.push_str(&format!("<h2>{recent_lbl}</h2>\n{no_msgs}\n"));
        }

        (right, content)
    };

    let mut env = Map::new();
    env.insert("USER_ID".into(), json!(target));
    env.insert(
        "PERMISSIONS".into(),
        json!({ "can_view_user_generated_access_tokens": view_tokens }),
    );
    env.insert("CONTEXT_USER_DISPLAY_NAME".into(), json!(short_name));

    let own = own_profile.is_some();
    if let Some(profile) = own_profile {
        if let Some(p) = profile {
            env.insert("PROFILE".into(), Value::Object(p));
        }
        let folder = canvas_db::users_rows::get_or_create_profile_pics_folder(pool, me, shell.root.id, now).await?;
        env.insert("folder_id".into(), json!(folder));
    }
    let page = ctx.page(Page {
        title: Some(crate::i18n::join_title(l, &[&title_name, &gname])),
        js_bundles,
        css_bundles,
        body_classes: if profiles { vec!["not-editing"] } else { vec![] },
        raw_env_keys: if own { vec!["PROFILE.known_user"] } else { vec![] },
        env,
        content,
        right_side: Some(right),
        crumbs: vec![
            Crumb::link(
                crate::i18n::t(l, "crumbs.people", "People", &[]),
                format!("/groups/{gid}/users"),
            ),
            Crumb::link(crumb, format!("/groups/{gid}/users/{target}")),
        ],
        active_tab: Some("people".into()),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

// ============================================================================
// GET /{courses,groups}/:id/users/:user_id/usage (`ContextController#roster_user_usage`)
// ============================================================================

fn aua_icon(cat: Option<&str>) -> &'static str {
    match cat.unwrap_or("") {
        "announcements" => "icon-announcement",
        "assignments" => "icon-assignment",
        "calendar" => "icon-calendar-month",
        "collaborations" => "icon-document",
        "conferences" => "icon-group",
        "external_tools" => "icon-link",
        "files" => "icon-download",
        "grades" => "icon-gradebook",
        "home" => "icon-home",
        "inbox" => "icon-message",
        "modules" => "icon-module",
        "outcomes" => "icon-outcomes",
        "pages" | "wiki" => "icon-document",
        "quizzes" => "icon-quiz",
        "roster" => "icon-user",
        "syllabus" => "icon-syllabus",
        "topics" => "icon-discussion",
        _ => "icon-question",
    }
}

/// `AssetUserAccess#readable_name` (`view`: rendered by the HTML view,
/// whose errors raise as `ActionView::Template::Error`).
async fn aua_readable_name(
    pool: &canvas_db::PgPool,
    row: &AssetUserAccessRow,
    locale: &str,
    view: bool,
) -> Result<String, Fallback> {
    use std::sync::LazyLock;
    static COURSE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"course_[0-9]+").expect("course regex"));
    static GROUP: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"group_([0-9]+)").expect("group regex"));
    static USER: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"user_[0-9]+").expect("user regex"));
    let raise = |class: &'static str, message: String| {
        if view { Fallback::raised("ActionView::Template::Error", message) } else { Fallback::raised(class, message) }
    };
    let Some(code) = row.asset_code.as_deref() else {
        return Ok(row.display_name.clone().unwrap_or_default());
    };
    if code.contains(':') {
        // `split(":")` drops trailing empty fields
        let mut split: Vec<&str> = code.split(':').collect();
        while split.last() == Some(&"") {
            split.pop();
        }
        let left = split.first().copied().unwrap_or("");
        let Some(&right) = split.get(1) else {
            return Err(raise("NoMethodError", "undefined method 'match?' for nil".into()));
        };
        if COURSE.is_match(right) {
            let s = match left {
                "announcements" => "Course Announcements",
                "assignments" => "Course Assignments",
                "calendar_feed" => "Course Calendar",
                "collaborations" => "Course Collaborations",
                "conferences" => "Course Conferences",
                "files" => "Course Files",
                "grades" => "Course Grades",
                "home" => "Course Home",
                "modules" => "Course Modules",
                "outcomes" => "Course Outcomes",
                "pages" => "Course Pages",
                "quizzes" => "Course Quizzes",
                "roster" => "Course People",
                "speed_grader" => "SpeedGrader",
                "syllabus" => "Course Syllabus",
                "topics" => "Course Discussions",
                _ => return Ok(format!("Course {}", crate::inflector::titleize(left))),
            };
            return Ok(crate::i18n::t_inferred(locale, s, &[]));
        }
        if let Some(m) = GROUP.captures(right) {
            // `Group.where(id: match[1]).first`
            let digits = &m[1];
            let gid = digits.parse::<i64>().map_err(|_| {
                raise(
                    "ActiveModel::RangeError",
                    format!("{} is out of range for ActiveModel::Type::Integer with limit 8 bytes", digits.trim_start_matches('0')),
                )
            })?;
            if let Some(gname) = udb::group_name_by_id(pool, gid).await? {
                let tmpl = match left {
                    "announcements" => "%{group_name} - Group Announcements",
                    "calendar_feed" => "%{group_name} - Group Calendar",
                    "collaborations" => "%{group_name} - Group Collaborations",
                    "conferences" => "%{group_name} - Group Conferences",
                    "files" => "%{group_name} - Group Files",
                    "home" => "%{group_name} - Group Home",
                    "pages" => "%{group_name} - Group Pages",
                    "roster" => "%{group_name} - Group People",
                    "topics" => "%{group_name} - Group Discussions",
                    _ => return Ok(format!("{gname} - Group {}", crate::inflector::titleize(left))),
                };
                return Ok(crate::i18n::t_inferred(locale, tmpl, &[("group_name", &gname)]));
            }
        }
        if USER.is_match(right) && left == "files" {
            return Ok(crate::i18n::t_inferred(locale, "User Files", &[]));
        }
        return Ok(row.display_name.clone().unwrap_or_default());
    }
    let dn = row.display_name.as_deref().unwrap_or("");
    let prefix = format!("{code} - ");
    Ok(dn.replace(&prefix, ""))
}

fn fmt_ts(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn round_if_whole(v: f64) -> String {
    if (v - v.trunc()).abs() < f64::EPSILON {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

pub async fn course_roster_user_usage(
    State(app): State<AppState>,
    Path((course_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    let json_fmt = wants_json(&req);
    if json_fmt {
        let lang = accept_language(&req);
        return api::serve(app, req, move |call| {
            course_usage_json(call, course_id, user_id, xhr, lang)
        })
        .await;
    }
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        course_usage_html(req, course_id, user_id, headers)
    })
    .await
}

async fn course_usage_json(
    call: Call,
    raw_course: String,
    raw_user: String,
    xhr: bool,
    lang: Option<String>,
) -> Result<Response, Fallback> {
    english(&call, lang.as_deref()).await?;
    let Some(login) = call.ctx.login.as_ref() else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    let me = login.user.id;
    // a non-API path renders the RecordNotFound HTML page even for JSON: Rails
    let cid = match crate::routes::courses::find_course(&call, &raw_course).await? {
        Ok(course) => course.id,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    // `@context.users.find(params[:user_id])`
    let uid = crate::api::find::find_id(&raw_user)?;
    let pool = call.ctx.app.db.default_pool();
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(cid)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(cid))
                .is_some_and(|c| p.grants(c, Some(UserId(me)), "read_reports"))
        })
        .await?;
    if !can_read {
        return Ok(finish_web(unauthorized(&call), xhr));
    }
    let Some(uid) = uid else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", cid, None)));
    };
    if udb::find_course_user(pool, cid, uid).await?.is_none() {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", cid, None)));
    }
    let all = udb::course_user_usage_rows(pool, cid, uid).await?;
    let base_url = format!("{}/courses/{cid}/users/{uid}/usage", call.origin);
    Ok(finish_web(usage_json(&call, &all, &base_url).await?, xhr))
}

/// `roster_user_usage`'s JSON: `Api.paginate(@accesses, default_per_page: 50)`,
/// each `as_json(methods: %i[readable_name asset_class_name icon])`.
async fn usage_json(call: &Call, all: &[udb::AssetUserAccessRow], base_url: &str) -> Result<Response, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut page = ApiPage::from_params(&call.params, all.len())
        .ok_or(Fallback::INVALID_PAGE)?;
    if call.params.get("per_page").is_none() {
        page.per_page = 50;
    }
    let slice = page.slice(all);
    let mut out = Vec::with_capacity(slice.len());
    for r in slice {
        let readable = aua_readable_name(pool, r, "en", false).await?;
        let cls = udb::usage_asset_class(pool, r).await?;
        let icon = aua_icon(r.asset_category.as_deref());
        let mut m = Map::new();
        m.insert("id".into(), json!(r.id));
        m.insert("asset_code".into(), json!(r.asset_code));
        m.insert("asset_group_code".into(), json!(r.asset_group_code));
        m.insert("user_id".into(), json!(r.user_id));
        m.insert("context_id".into(), json!(r.context_id));
        m.insert("context_type".into(), json!(r.context_type));
        m.insert("last_access".into(), r.last_access.map_or(Value::Null, |t| json!(fmt_ts(t))));
        m.insert("created_at".into(), json!(fmt_ts(r.created_at)));
        m.insert("updated_at".into(), json!(fmt_ts(r.updated_at)));
        m.insert("asset_category".into(), json!(r.asset_category));
        m.insert("view_score".into(), json!(r.view_score));
        m.insert("participate_score".into(), json!(r.participate_score));
        m.insert("action_level".into(), json!(r.action_level));
        m.insert("display_name".into(), json!(r.display_name));
        m.insert("membership_type".into(), json!(r.membership_type));
        m.insert("root_account_id".into(), json!(r.root_account_id));
        m.insert("readable_name".into(), json!(readable));
        m.insert("asset_class_name".into(), json!(cls));
        m.insert("icon".into(), json!(icon));
        out.push(json!({ "asset_user_access": Value::Object(m) }));
    }
    let mut res = call.json(Value::Array(out));
    let link = page.link_header(base_url, &call.params);
    if !link.is_empty()
        && let Ok(hv) = HeaderValue::from_str(&link)
    {
        res.headers_mut().insert(header::LINK, hv);
    }
    Ok(res)
}

async fn course_usage_html(
    mut req: Req,
    raw_course: String,
    raw_user: String,
    headers: HeaderMap,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let cid = match crate::routes::courses::page_course_id(&req, &raw_course, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let uid = crate::api::find::find_id(&raw_user)?;
    let ctx = CourseShell::load(&req, &shell, cid, &["read_reports"]).await?;
    if !ctx.can("read_reports") {
        let opts = crate::routes::discussions::pages::CourseUnauthOpts {
            js_env_from_view: true,
            ..Default::default()
        };
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req, &shell, ctx, &headers, opts,
        )
        .await;
    }
    // the view's times are in `Time.zone`
    let zone = shell.zone()?;
    let pool = req.ctx.app.db.default_pool();
    let Some(uid) = uid else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", cid, None)));
    };
    let Some(user) = udb::find_course_user(pool, cid, uid).await? else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", cid, None)));
    };
    let all = udb::course_user_usage_rows(pool, cid, uid).await?;
    let total_pages = all.len().div_ceil(50).max(1);
    let current = req.params.get("page").map(crate::api::paginate::ruby_to_i).unwrap_or(1).max(1);
    let start = (current as usize - 1).saturating_mul(50);
    let l = shell.locale.as_str();
    let last_activity = udb::course_user_last_activity_at(pool, cid, uid).await?;
    let now = zone.utc_to_local(req.ctx.clock.now_naive());
    let exp_date = now
        .date()
        .with_year(now.date().year() - 2)
        .unwrap_or_else(|| {
            chrono::NaiveDate::from_ymd_opt(now.date().year() - 2, 2, 28)
                .expect("Feb 28 is always valid")
        });
    let exp_dt = exp_date
        .and_hms_opt(0, 0, 0)
        .expect("midnight is a valid time");
    let exp_str = crate::i18n::date_string(l, exp_dt, now);

    let name = user.name.clone().unwrap_or_default();
    let short_name = user.short_name.clone().or(user.name.clone()).unwrap_or_default();

    let report_hdr = html_escape(&crate::i18n::t(
        l,
        "context.roster_user_usage.headings.user_access_report",
        "%{user} Access Report",
        &[("user", &name)],
    ));
    let mut content = format!("<h1>{report_hdr}</h1>\n");
    if let Some(la) = last_activity {
        let dt_s = crate::i18n::datetime_string_event(l, zone.utc_to_local(la), now);
        let la_msg = html_escape(&crate::i18n::t_inferred(
            l,
            "This user's last activity in the course was %{datetime}",
            &[("datetime", &dt_s)],
        ));
        content.push_str(&format!("<p><em>\n  {la_msg}\n</em></p>\n"));
    }
    let exp_msg = html_escape(&crate::i18n::t_inferred(
        l,
        "Items last accessed before %{date} may not be shown.",
        &[("date", &exp_str)],
    ));
    let th_content = html_escape(&crate::i18n::t(
        l,
        "context.roster_user_usage.table_headings.content",
        "Content",
        &[],
    ));
    let th_viewed = html_escape(&crate::i18n::t(
        l,
        "context.roster_user_usage.table_headings.num_times_viewed",
        "Times Viewed",
        &[],
    ));
    let th_part = html_escape(&crate::i18n::t(
        l,
        "context.roster_user_usage.table_headings.num_times_participated",
        "Times Participated",
        &[],
    ));
    let th_last = html_escape(&crate::i18n::t(
        l,
        "context.roster_user_usage.table_headings.last_viewed_time",
        "Last Viewed",
        &[],
    ));
    let dir_right = crate::i18n::direction(l, "right");
    content.push_str(&format!(
        "<p><em>\n  {exp_msg}\n</em></p>\n\
         <div id=\"usage_report\">\n\
         <table class=\"ic-Table\">\n  <thead>\n    <tr>\n      <th>{th_content}</th>\n\
         <th style=\"text-align: {dir_right};\">{th_viewed}</th>\n\
         <th style=\"text-align: {dir_right};\">{th_part}</th>\n\
         <th>{th_last}</th>\n    </tr>\n  </thead>\n  <tbody>\n"
    ));
    for r in all.iter().skip(start).take(50) {
        let readable = aua_readable_name(pool, r, l, true).await?;
        let cls = udb::usage_asset_class(pool, r).await?.unwrap_or_default();
        let icon = aua_icon(r.asset_category.as_deref());
        let mut view = r.view_score.unwrap_or(0.0);
        if r.asset_group_code.as_deref() == Some("quizzes") {
            view -= r.participate_score.unwrap_or(0.0);
        }
        let part = r
            .participate_score
            .map(|p| format!("{p}"))
            .unwrap_or_default();
        let last_iso = r.last_access.map(|t| crate::page::env_helpers::iso8601_in(&zone, t)).unwrap_or_default();
        let last_str = r
            .last_access
            .map(|t| crate::i18n::datetime_string_event(l, zone.utc_to_local(t), now))
            .unwrap_or_default();
        content.push_str(&format!(
            "    <tr class=\"access {cls}\">\n      <td class=\"name_holder\">\n        <i class=\"icon {icon}\" aria-hidden=\"true\"></i>\n        <span class=\"readable_name\">{}</span>\n      </td>\n      <td class=\"view_score\">{}</td>\n      <td class=\"participate_score\">{part}</td>\n      <td class=\"last_viewed time_ago_date\" data-timestamp=\"{last_iso}\">{}</td>\n    </tr>\n",
            html_escape(&readable),
            round_if_whole(view),
            html_escape(&last_str),
        ));
    }
    content.push_str(
        "    <tr class=\"access blank\" style=\"display: none;\">\n      <td class=\"name_holder\">\n        <i class=\"icon\" aria-hidden=\"true\"></i>\n        <span class=\"readable_name\">&nbsp;</span>\n      </td>\n      <td class=\"view_score\">&nbsp;</td>\n      <td class=\"participate_score\">&nbsp;</td>\n      <td class=\"last_viewed time_ago_date\">&nbsp;</td>\n    </tr>\n  </tbody>\n</table>\n</div>\n",
    );

    let path = format!("/courses/{cid}/users/{uid}/usage");
    let defaults = [("context_id", cid.to_string()), ("context_type", "Course".to_owned())];
    content.push_str(&page::will_paginate::render(
        current, total_pages as i64, |p| page::will_paginate::href(&path, &req.params, &defaults, p), None,
    ));
    let back_lbl = html_escape(&crate::i18n::t(
        l,
        "context.roster_user_usage.links.back_to_user",
        "Back to User Page",
        &[],
    ));
    let right = format!(
        "<a class=\"btn button-sidebar-wide\" href=\"/courses/{cid}/users/{uid}\">\n  <i class=\"icon-arrow-left\"></i>\n  {back_lbl}\n</a>\n"
    );
    let mut env = Map::new();
    env.insert(
        "context_url".into(),
        json!(format!("/courses/{cid}/users/{uid}/usage.json")),
    );
    env.insert("accesses_total_pages".into(), json!(total_pages));

    let page = ctx.page(Page {
        title: Some(crate::i18n::t(
            l,
            "context.roster_user_usage.titles.access_report",
            "Access Report",
            &[],
        )),
        css_bundles: vec!["roster_user_usage"],
        env,
        content,
        right_side: Some(right),
        crumbs: vec![
            Crumb::link(
                crate::i18n::t(l, "crumbs.people", "People", &[]),
                format!("/courses/{cid}/users"),
            ),
            Crumb::link(&short_name, format!("/courses/{cid}/users/{uid}")),
            Crumb::text(crate::i18n::t(l, "crumbs.access_report", "Access Report", &[])),
        ],
        active_tab: Some("people".into()),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

pub async fn group_roster_user_usage(
    State(app): State<AppState>,
    Path((group_id, user_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let xhr = is_xhr(&req);
    let json_fmt = wants_json(&req);
    if json_fmt {
        let lang = accept_language(&req);
        return api::serve(app, req, move |call| {
            group_usage_json(call, group_id, user_id, xhr, lang)
        })
        .await;
    }
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        group_usage_html(req, group_id, user_id, headers)
    })
    .await
}

async fn group_usage_json(
    call: Call,
    raw_group: String,
    raw_user: String,
    xhr: bool,
    lang: Option<String>,
) -> Result<Response, Fallback> {
    english(&call, lang.as_deref()).await?;
    let Some(login) = call.ctx.login.as_ref() else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    let me = login.user.id;
    let Some(gid) = crate::api::find::group_id(&call.ctx, &raw_group).await? else {
        // the RecordNotFound HTML page, even for JSON: Rails
        return Err(Fallback::NOT_FOUND);
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(group) = canvas_db::groups_collab_store::find_group(pool, gid).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let scope = GroupScope {
        users: vec![UserId(me)],
        groups: vec![group.id],
        accounts: vec![AccountId(group.account_id), AccountId(group.root_account_id)],
        courses: if group.context_type == "Course" {
            vec![CourseId(group.context_id)]
        } else {
            vec![]
        },
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let can_read = perm
        .ask(|p| {
            p.facts
                .group_facts
                .groups
                .get(&group.id)
                .is_some_and(|g| p.grants(g, Some(UserId(me)), "read_reports"))
        })
        .await?;
    if !can_read {
        return Ok(finish_web(unauthorized(&call), xhr));
    }
    // `@context.users.find(params[:user_id])`; a group's own context holds
    // no groups, so `contexts` is just the group
    let at = || Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Group", group.id, None));
    let uid = crate::api::find::find_id(&raw_user)?.ok_or_else(at)?;
    if !udb::group_has_user(pool, group.id, uid).await? {
        return Err(at());
    }
    let all = udb::group_user_usage_rows(pool, group.id, uid).await?;
    let base_url = format!("{}/groups/{}/users/{uid}/usage", call.origin, group.id);
    Ok(finish_web(usage_json(&call, &all, &base_url).await?, xhr))
}

async fn group_usage_html(
    mut req: Req,
    raw_group: String,
    _raw_user: String,
    headers: HeaderMap,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let Some(gid) = crate::api::find::group_id(&req.ctx, &raw_group).await? else {
        return page::error_pages::not_found_page(&req, &headers, None).await;
    };
    let ctx = GroupShell::load(&req, &shell, gid, &[]).await?;
    // Group has no policy rule granting read_reports, even for an
    // account administrator. The action stops at authorized_action.
    let public = ctx
        .group
        .is_public
        .unwrap_or(false)
        .then(|| ctx.group.name.clone().unwrap_or_default());
    let wrap = Box::new(move |p| Page {
        js_env_from_view: true,
        ..ctx.page(p)
    });
    crate::routes::groups_collab::pages::render_unauthorized_page(
        &req, &shell, &headers, wrap, public.as_deref(), None, false,
    ).await
}
