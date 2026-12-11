//! `ProfileController#settings` HTML page (`GET /profile/settings`)
//! and `ProfileController#show` delegation (`GET /profile` when `!enable_profiles`).
//!
//! Matches `app/controllers/profile_controller.rb#settings`,
//! `app/views/profile/profile.html.erb`, `_ways_to_contact.html.erb`,
//! `_access_token.html.erb`, `_email_select.html.erb`, `_sms_select.html.erb`,
//! and `app/views/shared/_locale_warning.html.erb`.

use std::fmt::Write as _;

use axum::extract::{Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::users_rows as db;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::load_groups;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::{Need, Rows, Unported, View};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::error_pages::ErrorAt;
use crate::page::{self, Crumb, Page, Req, Shell, assets, nav};
use crate::policy_flags::PolicyFlags;
use crate::routes::accounts::settings_data::{CROWDSOURCED_LOCALES, LOCALES, TIME_ZONES};

pub async fn settings(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| settings_page(r, headers)).await
}

pub async fn profile_show_self(State(app): State<AppState>, req: Request) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| profile_show_self_page(r, headers)).await
}

async fn profile_show_self_page(req: Req, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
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
async fn about_page(req: Req, raw_id: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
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
    let form = other_profile_form(&req, &shell, &target, false).await?;
    let tid = target.id;
    let short_name = target.short_name.clone().or_else(|| target.name.clone()).unwrap_or_default();
    let mut main = String::with_capacity(form.len() + 256);
    main.push_str("  <div class=\"header-block legacy\">\n    <div  class=\"account-info-block\">\n");
    main.push_str(&form);
    main.push_str("    </div>\n    <div  class=\"button-area-block\">\n    </div>\n  </div>\n");
    let content = profile_page_html(&main);

    let mut env = Map::new();
    env.insert("enable_gravatar".into(), Value::Bool(shell.root_settings.not_false("enable_gravatar")));
    let crumbs = if shell.flag(page::Owner::Root, "instui_nav") {
        vec![
            Crumb::link(short_name, format!("/about/{tid}")),
            Crumb::text("Profile"),
        ]
    } else {
        vec![Crumb::link(format!("{short_name}'s Profile"), format!("/about/{tid}"))]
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

/// `shared/_profile_form` for another user (`profile_data` without edit
/// rights), from `<form>` to `</form>`: profile#show and the course roster's
/// profiles page (`context/new_roster_user`) both render it.
/// `avatars_ok`: the caller renders the avatar block (`service_enabled?(:avatars)`).
pub(crate) async fn other_profile_form(
    req: &Req,
    shell: &Shell,
    target: &db::ProfileSettingsUserRow,
    avatars_ok: bool,
) -> Result<String, Fallback> {
    use crate::routes::inbox::address_book::AddressBook;
    if shell.fake_student() {
        return Err(Fallback("student view user"));
    }
    if shell.user.locale.is_some() || shell.root.default_locale.is_some() {
        return Err(Fallback("profile#show non-default locale"));
    }
    if !avatars_ok && service_enabled(shell.root.allowed_services.as_deref(), "avatars") {
        return Err(Fallback("profile#show avatar block"));
    }
    let root_settings = &shell.root_settings;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let tid = target.id;
    let now = req.ctx.clock.now_naive();
    // `user.user_services.visible`, filtered by feature/service
    if db::list_user_services(pool, tid, None, true).await?.iter().any(|_| true) {
        return Err(Fallback("profile#show visible user_services"));
    }

    // `viewer.address_book.known_user(profile_owner)` and its commonality
    let call = crate::api::Call {
        ctx: req.ctx.clone(),
        params: req.params.clone(),
        enc: crate::api::Encoding::default(),
        origin: req.base_url(),
    };
    let mut ab = AddressBook::load(&call, me, &[], &[]).await?;
    let known = ab.load_messageable_users(pool, &[tid], None, None, true).await?;
    let Some(entry) = known.into_iter().find(|e| e.user.id == tid) else {
        return Err(Fallback("profile#show unknown user"));
    };
    let course_ids: Vec<i64> = entry.common.courses.keys().copied().filter(|&c| c != 0).collect();
    let group_ids: Vec<i64> = entry.common.groups.keys().copied().collect();
    // `Course.active.where(id:)` / `Group.active.collaborative` have no ORDER BY
    if course_ids.len() > 1 || group_ids.len() > 1 {
        return Err(Fallback("profile#show several common contexts"));
    }
    // `course_json`/`group_json` `html_url` use `HostUrl.context_host`
    // (Rails drops the port: `X-Canvas-Test-Host: h:1234` gives `http://h`)
    let context_origin = format!("http://{}", req.test_host.as_deref().map_or("localhost", |h| h.split(':').next().unwrap_or(h)));
    let mut contexts: Vec<(String, String, String)> = Vec::new();
    for cid in &course_ids {
        if let Some(name) = db::active_course_name(pool, *cid).await? {
            let roles: Vec<&str> = entry.common.courses[cid].iter().map(|t| readable_enrollment_type(t)).collect();
            contexts.push((roles.join(", "), format!("{context_origin}/courses/{cid}"), name));
        }
    }
    for gid in &group_ids {
        if let Some(name) = db::active_collaborative_group_name(pool, *gid).await? {
            let roles = entry.common.groups[gid].join(", ");
            contexts.push((roles, format!("{context_origin}/groups/{gid}"), name));
        }
    }

    // viewer rights: `:remove_avatar` on the owner, `current_user_is_account_admin`
    let scope = canvas_policy::enrollment_facts::GroupScope {
        users: vec![UserId(me), UserId(tid)],
        accounts: vec![AccountId(shell.root.id), AccountId(shell.site_admin)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let can_remove_avatar = pflags
        .settle(&fenv, |flags| {
            let p = Policy::new(&facts, flags, now);
            p.grants(&p.facts.users[&UserId(tid)], Some(UserId(me)), "remove_avatar")
        })
        .await.map_err(Fallback::from)?;
    let is_account_admin = facts.account_users.iter().any(|au| {
        au.user == UserId(me) && au.active && (au.account == AccountId(shell.root.id) || au.account == AccountId(shell.site_admin))
    });

    let profile_row = db::find_user_profile(pool, tid).await?;
    let show_pronunciation = root_settings.truthy("enable_name_pronunciation");
    let can_change_pronunciation = if show_pronunciation
        && ["students", "teachers", "admins"]
            .iter()
            .any(|r| root_settings.truthy(&format!("allow_name_pronunciation_edit_for_{r}")))
    {
        let (role_types, is_acct_admin) =
            canvas_db::fuc_tail3_rows::user_pronunciation_roles(pool, tid, shell.root.id).await?;
        (root_settings.truthy("allow_name_pronunciation_edit_for_students")
            && role_types.iter().any(|t| t == "StudentEnrollment"))
            || (root_settings.truthy("allow_name_pronunciation_edit_for_teachers")
                && role_types
                    .iter()
                    .any(|t| matches!(t.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment")))
            || (root_settings.truthy("allow_name_pronunciation_edit_for_admins") && is_acct_admin)
    } else {
        false
    };
    let links = match &profile_row {
        Some(pr) => db::user_profile_links(pool, pr.id).await?,
        None => Vec::new(),
    };
    let short_name = target.short_name.clone().or_else(|| target.name.clone()).unwrap_or_default();
    let name = html_esc(&short_name);
    let title = html_esc(profile_row.as_ref().and_then(|p| p.title.as_deref()).unwrap_or(""));
    let bio = profile_row.as_ref().and_then(|p| p.bio.clone());
    let pronunciation = profile_row.as_ref().and_then(|p| p.pronunciation.as_deref());

    let target_pronouns = target
        .pronouns
        .as_deref()
        .filter(|_| root_settings.truthy("can_add_pronouns"))
        .map(|p| crate::i18n::pronouns(shell.locale.as_str(), p));
    let pron_html = target_pronouns
        .as_deref()
        .map(|p| format!("<i>({})</i>", html_esc(p)))
        .unwrap_or_default();
    let mut o = String::with_capacity(4096);
    o.push_str("<form id=\"edit_profile_form\" class=\"ic-Form-control\" novalidate=\"novalidate\" action=\"/profile/update_profile\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" />\n");
    o.push_str("  <div class=\"content-block\">\n    <div class=\"profileContent__Block\">\n");
    let _ = write!(o, "      <h2 class=\"hide-if-editing\">{name} {pron_html}</h2>\n        <h2 class=\"show-if-editing\">{name} {pron_html}</h2>\n");
    if can_change_pronunciation {
        let _ = write!(
            o,
            "        <p class=\"show-if-editing\">\n          <label class=\"ic-Label\">Name Pronunciation\n            <input id=\"name_pronunciation_input\" class=\"ic-Input\" type=\"text\" name=\"user_profile[pronunciation]\" value=\"{}\">\n          </label>\n          <span class=\"profile-tip\">To confirm the correct pronunciation of your name, enter a phonetic pronunciation.</span>\n        </p>\n",
            html_esc(pronunciation.unwrap_or("")),
        );
    }
    if target_pronouns.is_some() || root_settings.truthy("can_add_pronouns") {
        render_profile_pronouns_select(
            &mut o,
            shell,
            target_pronouns.as_deref(),
            is_account_admin,
        );
    }
    let _ = write!(
        o,
        "      <div class=\"profileDetails\">\n        <span class=\"hide-if-editing\">{title}</span>\n          <span class=\"show-if-editing\">{title}</span>\n      </div>\n"
    );
    if can_remove_avatar {
        let _ = write!(
            o,
            "          <a id=\"remove_avatar_link\" href=\"{}/images/users/{tid}\">Remove avatar picture</a>\n",
            req.base_url()
        );
    } else if !req.ctx.session.as_ref().is_some_and(|s| s.reported_avatars.contains(&tid)) {
        let _ = write!(
            o,
            "          <a id=\"report_avatar_link\" href=\"{}/images/users/{tid}/report\">Report inappropriate picture</a>\n",
            req.base_url()
        );
    } else {
        o.push_str("          <div id=\"avatar_is_reported\">This image has been reported.</div>\n");
    }
    if show_pronunciation {
        o.push_str("        <div class=\"hide-if-editing\">\n          <h3 class=\"profileHeader\">Name Pronunciation</h3>\n");
        match pronunciation.filter(|p| !p.trim().is_empty()) {
            Some(p) => {
                let _ = write!(o, "            <p id=\"name_pronunciation\">{}</p>\n", html_esc(p));
            }
            None => o.push_str("            <p id=\"name_pronunciation_empty_message\">No name pronunciation provided</p>\n"),
        }
        o.push_str("        </div>\n");
    }
    o.push_str("      <div class=\"show-if-editing edit-contact-methods\">\n        <h3 class=\"profileHeader\">Contact</h3>\n          <p>No registered services, you can add some on the <a href=\"/profile/settings\">settings</a> page.</p>\n      </div>\n");
    o.push_str("      <div class=\"hide-if-editing\">\n        <h3 class=\"profileHeader\">Contact</h3>\n          <ul class=\"social-links\">\n");
    if is_account_admin {
        let full_name = target.name.clone().unwrap_or_default();
        let encoded_name = form_urlencode(&full_name);
        let _ = write!(
            o,
            "              <li><a href=\"{}\" class=\"social hide-text message\" title=\"Message\" data-tooltip>Message {name} in Canvas</a></li>\n",
            // `message_user_path(user)` without a context
            html_esc(&format!("/conversations?context_id=&user_id={tid}&user_name={encoded_name}"))
        );
    }
    o.push_str("          </ul>\n      </div>\n");
    o.push_str("      <div>\n        <div class=\"hide-if-editing\">\n          <h3 id=\"profile_bio_label\" class=\"profileHeader\">Biography</h3>\n");
    match bio.as_deref().filter(|b| !b.is_empty()) {
        Some(b) => {
            let formatted = format_message_plain(b).ok_or(Fallback("profile#show bio with links"))?;
            let _ = write!(o, "            <div id=\"biography\">{formatted}</div>\n");
        }
        None => o.push_str("            <p id=\"biography_empty_message\">No biography has been added</p>\n"),
    }
    o.push_str("        </div>\n      </div>\n");
    o.push_str("      <div>\n          <div class=\"hide-if-editing\">\n            <h3 class=\"profileHeader\">Enrollments</h3>\n              <ul>\n");
    for (roles, url, cname) in &contexts {
        let _ = write!(
            o,
            "                  <li class=\"profileEnrollment__Items\">{} in <a href=\"{}\">{}</a></li>\n",
            html_esc(roles),
            html_esc(url),
            html_esc(cname)
        );
    }
    o.push_str("              </ul>\n          </div>\n      </div>\n");
    let mut link_list = String::new();
    if links.is_empty() {
        link_list.push_str("            <p id=\"links_empty_message\">No links have been added</p>\n");
    } else {
        link_list.push_str("            <ul class=\"profileLink\">\n");
        for l in &links {
            let _ = write!(
                link_list,
                "                <li class=\"profileLink__Item\">\n                  <i class=\"icon-link\" role=\"presentation\"></i>\n                  <a href=\"{}\">{}</a>\n                </li>\n",
                html_esc(&add_uri_scheme_name(l.url.as_deref().unwrap_or(""))),
                html_esc(l.title.as_deref().unwrap_or(""))
            );
        }
        link_list.push_str("            </ul>\n");
    }
    let _ = write!(
        o,
        "      <div class=\"profile_links\">\n        <h3 class=\"profileHeader\">Links</h3>\n        <div class=\"hide-if-editing\">\n{link_list}        </div>\n          <div class=\"show-if-editing\">\n{link_list}          </div>\n      </div>\n"
    );
    o.push_str("    </div>\n  </div>\n</form>\n");
    Ok(o)
}

/// `Enrollment.readable_type`.
fn readable_enrollment_type(t: &str) -> &'static str {
    match t {
        "TeacherEnrollment" => "Teacher",
        "TaEnrollment" => "TA",
        "DesignerEnrollment" => "Designer",
        "ObserverEnrollment" => "Observer",
        _ => "Student",
    }
}

/// `ProfileController#show` for the current user (`profile/show.html.erb`
/// with `shared/_profile_main` and `shared/_profile_form`).
/// The owner's `@user_data` and `shared/_profile_main` (legacy view), shared by
/// `/about/:id` and the roster page: `ENV.PROFILE` (when editable), the user's
/// short name, and the header block. No writes: the caller creates the
/// profile pictures folder (`ENV.folder_id`) once nothing can fall back.
pub(crate) struct OwnProfile {
    pub profile: Option<Map<String, Value>>,
    pub short_name: String,
    pub main_html: String,
}

pub(crate) async fn own_profile_main(req: &Req, shell: &Shell) -> Result<OwnProfile, Fallback> {
    if shell.fake_student() {
        return Err(Fallback("student view user"));
    }
    if shell.user.locale.is_some() || shell.root.default_locale.is_some() {
        return Err(Fallback("profile#show non-default locale"));
    }
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let root_id = shell.root.id;
    let now = req.ctx.clock.now_naive();
    let Some(user) = db::find_user_for_profile_settings(pool, me).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let pseudonyms = db::list_active_pseudonyms_for_settings(pool, me).await?;
    // `user.user_services` (all of them, for the owner)
    if !db::list_user_services(pool, me, None, false).await?.is_empty() {
        return Err(Fallback("profile#show user_services"));
    }
    let need = Need { users: vec![me], viewer: Some(me), ..Need::default() };
    let rows = Rows::load(pool, &need, root_id).await?;
    let mut pscope = rows.policy_scope(Some(me), root_id);
    for a in std::iter::once(shell.site_admin).chain(pseudonyms.iter().map(|p| p.account_id)) {
        if !pscope.accounts.contains(&AccountId(a)) {
            pscope.accounts.push(AccountId(a));
        }
    }
    let facts = load_groups(pool, &pscope).await?;
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let (can_read_sis, can_read_email, can_manage_root, can_manage_courses_admin) = pflags
        .settle(&fenv, |flags| {
            let p = Policy::new(&facts, flags, now);
            let u = &p.facts.users[&UserId(me)];
            let r = p.account(AccountId(root_id));
            (
                p.grants(u, Some(UserId(me)), "read_sis") || p.grants(r, Some(UserId(me)), "read_sis"),
                p.grants(u, Some(UserId(me)), "read_email_addresses"),
                p.grants(r, Some(UserId(me)), "manage"),
                p.grants(r, Some(UserId(me)), "manage_courses_admin"),
            )
        })
        .await.map_err(Fallback::from)?;
    let ed = details_editable(&pseudonyms, user.avatar_state.as_deref());
    let l = shell.locale.as_str();
    let can_add_pronouns = shell.root_settings.truthy("can_add_pronouns");
    let mut profile = profile_core_json(ProfileCore {
        req,
        pflags: &mut pflags,
        fenv: &fenv,
        facts: &facts,
        rows: &rows,
        me,
        root_id,
        now,
        can_read_sis,
        can_read_email,
        time_zone: user.time_zone.as_deref(),
        uuid: user.uuid.as_deref(),
        lti_context_id: user.lti_context_id.as_deref(),
        locale: l,
        user_locale: shell.user.locale.as_deref(),
        can_add_pronouns,
        pronouns: user.pronouns.as_deref(),
    })
    .await?;
    let profile_row = db::find_user_profile(pool, me).await?;
    let links = match &profile_row {
        Some(pr) => db::user_profile_links(pool, pr.id).await?,
        None => Vec::new(),
    };
    profile.insert("user_services".into(), json!([]));
    profile.insert(
        "links".into(),
        Value::Array(links.iter().map(|l| json!({ "url": l.url, "title": l.title })).collect()),
    );
    for (k, v) in [
        ("can_edit_name", ed.name),
        ("can_edit_bio", ed.bio),
        ("can_edit_title", ed.title),
        ("can_edit_profile_links", ed.links),
        ("can_edit", ed.profile),
        ("can_edit_channels", ed.channels),
        ("can_edit_avatar", ed.avatar),
    ] {
        profile.insert(k.into(), Value::Bool(v));
    }
    profile.insert("known_user".into(), known_user_json(pool, me, can_add_pronouns, l).await?);
    profile.insert("common_contexts".into(), json!([]));

    let short_name = profile.get("short_name").and_then(Value::as_str).unwrap_or("").to_string();
    let pronouns = profile.get("pronouns").and_then(Value::as_str).map(str::to_string);
    let title = profile_row.as_ref().and_then(|p| p.title.clone());
    let bio = profile_row.as_ref().and_then(|p| p.bio.clone());
    let pronunciation = profile_row.as_ref().and_then(|p| p.pronunciation.clone());

    let can_change_pronunciation = if shell.root_settings.truthy("enable_name_pronunciation")
        && ["students", "teachers", "admins"]
            .iter()
            .any(|r| shell.root_settings.truthy(&format!("allow_name_pronunciation_edit_for_{r}")))
    {
        let (role_types, is_acct_admin) =
            canvas_db::fuc_tail3_rows::user_pronunciation_roles(pool, me, root_id).await?;
        (shell.root_settings.truthy("allow_name_pronunciation_edit_for_students")
            && role_types.iter().any(|t| t == "StudentEnrollment"))
            || (shell.root_settings.truthy("allow_name_pronunciation_edit_for_teachers")
                && role_types
                    .iter()
                    .any(|t| matches!(t.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment")))
            || (shell.root_settings.truthy("allow_name_pronunciation_edit_for_admins") && is_acct_admin)
    } else {
        false
    };
    let main_html = profile_main_html(&ProfileHtml {
        shell,
        user: &user,
        short_name: &short_name,
        pronouns: pronouns.as_deref(),
        title: title.as_deref(),
        bio: bio.as_deref(),
        pronunciation: pronunciation.as_deref(),
        links: &links,
        ed: &ed,
        can_manage_root,
        can_manage_courses_admin,
        can_change_pronunciation,
    })?;
    Ok(OwnProfile { profile: ed.profile.then_some(profile), short_name, main_html })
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
    let content = profile_page_html(&main_html);
    let crumbs = if shell.flag(page::Owner::Root, "instui_nav") {
        vec![
            Crumb::link(short_name, format!("/about/{me}")),
            Crumb::text("Profile"),
        ]
    } else {
        vec![Crumb::link(format!("{short_name}'s Profile"), format!("/about/{me}"))]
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

struct ProfileHtml<'a> {
    shell: &'a Shell,
    user: &'a db::ProfileSettingsUserRow,
    short_name: &'a str,
    pronouns: Option<&'a str>,
    title: Option<&'a str>,
    bio: Option<&'a str>,
    pronunciation: Option<&'a str>,
    links: &'a [db::UserProfileLinkRow],
    ed: &'a DetailsEditable,
    can_manage_root: bool,
    can_manage_courses_admin: bool,
    can_change_pronunciation: bool,
}

/// `shared/_profile_form.html.erb:41-48` pronouns `<select>` element.
fn render_profile_pronouns_select(
    o: &mut String,
    shell: &Shell,
    user_pronouns: Option<&str>,
    can_manage_courses_admin: bool,
) {
    let l = shell.locale.as_str();
    let can_add = shell.root_settings.truthy("can_add_pronouns");
    let can_change = shell.root_settings.not_false("can_change_pronouns");
    let disabled = !can_change && (!can_add || !can_manage_courses_admin);
    let mut opts: Vec<String> = Vec::new();
    if can_add {
        let root_yaml = parse_yaml_hash(shell.root.settings.as_deref());
        if let Some(Yaml::Array(arr)) = yget(&root_yaml, "pronouns") {
            for item in arr {
                if let Some(s) = item.as_str() {
                    let tr = crate::i18n::pronouns(l, s);
                    if !opts.contains(&tr) {
                        opts.push(tr);
                    }
                }
            }
        } else {
            for def in ["she_her", "he_him", "they_them"] {
                opts.push(crate::i18n::pronouns(l, def));
            }
        }
    }
    if let Some(up) = user_pronouns
        && !up.is_empty()
        && !opts.iter().any(|x| x == up)
    {
        opts.push(up.to_string());
    }
    let dis = if disabled { " disabled=\"disabled\"" } else { "" };
    o.push_str("        <label for=\"pronouns\"class=\"show-if-editing ic-Label\">Pronouns</label>\n        <select name=\"pronouns\" id=\"pronouns\" class=\"show-if-editing\"");
    o.push_str(dis);
    o.push_str("><option value=\"\">None</option>");
    for opt in opts {
        let sel = if user_pronouns == Some(opt.as_str()) {
            " selected=\"selected\""
        } else {
            ""
        };
        let esc = html_esc(&opt);
        let _ = write!(o, "\n<option{sel} value=\"{esc}\">{esc}</option>");
    }
    o.push_str("</select>\n");
}

/// `profile/profile.html.erb` around `shared/_profile_main`.
fn profile_page_html(main: &str) -> String {
    format!("<div class=\"ic-Profile-layout\">\n  <h1>User Profile</h1>\n\n  <div class=\"ic-Profile-layout__Primary\">\n    \n{main}  </div>\n</div>\n")
}

/// `shared/_profile_main` for the owner, legacy view.
fn profile_main_html(h: &ProfileHtml<'_>) -> Result<String, Fallback> {
    let root_settings = &h.shell.root_settings;
    let name = html_esc(h.short_name);
    let pron = h.pronouns.map(|p| format!("<i>({})</i>", html_esc(p))).unwrap_or_default();
    let mut o = String::with_capacity(4096);
    o.push_str("  <div class=\"header-block legacy\">\n    <div  class=\"account-info-block\">\n");
    if service_enabled(h.shell.root.allowed_services.as_deref(), "avatars") {
        // `avatar(@user_data[:id], size: 128, url: nil, ...)`: a span, sized
        let av = html_esc(&h.shell.avatar_url);
        o.push_str("        <div class=\"image-block-image profile-avatar-wrapper\">\n");
        if h.ed.avatar {
            let _ = write!(
                o,
                "            <span class=\"fs-exclude avatar profile_pic_link\" style=\"background-image: url({av});width: 128px;height: 128px\"><span class=\"screenreader-only\">{name}</span><i class=\"icon-edit\"></i></span>\n                <button id=\"profile-edit-link\" class=\"btn btn-small profile-edit-link\" aria-label=\"Click to change profile picture for {name}\">\n                    Edit Profile Picture\n                </button>\n                <div id=\"avatar-modal-mount\"></div>\n"
            );
        } else {
            let _ = writeln!(
                o,
                "            <span class=\"fs-exclude avatar \" style=\"background-image: url({av});width: 128px;height: 128px\"><span class=\"screenreader-only\">{name}</span></span>"
            );
        }
        o.push_str("        </div>\n");
    }
    o.push_str("<form id=\"edit_profile_form\" class=\"ic-Form-control\" novalidate=\"novalidate\" action=\"/profile/update_profile\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" />\n");
    o.push_str("  <div class=\"content-block\">\n    <div class=\"profileContent__Block\">\n");
    let _ = write!(o, "      <h2 class=\"hide-if-editing\">{name} {pron}</h2>\n");
    if h.ed.name {
        let _ = write!(
            o,
            "        <label class=\"show-if-editing ic-Label\">Name\n          <span aria-hidden=\"true\" title=\"This field is required\" class=\"required_symbol\"> *</span>\n          <input id=\"name_input\" class=\"ic-Input labeled-error\" type=\"text\" name=\"user[short_name]\" value=\"{name}\" required aria-required=\"true\">\n        </label>\n"
        );
    } else {
        let _ = write!(o, "        <h2 class=\"show-if-editing\">{name} {pron}</h2>\n");
    }
    let show_pronunciation = root_settings.truthy("enable_name_pronunciation");
    if h.can_change_pronunciation {
        let _ = write!(
            o,
            "        <p class=\"show-if-editing\">\n          <label class=\"ic-Label\">Name Pronunciation\n            <input id=\"name_pronunciation_input\" class=\"ic-Input\" type=\"text\" name=\"user_profile[pronunciation]\" value=\"{}\">\n          </label>\n          <span class=\"profile-tip\">To confirm the correct pronunciation of your name, enter a phonetic pronunciation.</span>\n        </p>\n",
            html_esc(h.pronunciation.unwrap_or("")),
        );
    }
    if h.pronouns.is_some() || root_settings.truthy("can_add_pronouns") {
        render_profile_pronouns_select(&mut o, h.shell, h.pronouns, h.can_manage_courses_admin);
    }
    let title = html_esc(h.title.unwrap_or(""));
    o.push_str("      <div class=\"profileDetails\">\n");
    let _ = write!(o, "        <span class=\"hide-if-editing\">{title}</span>\n");
    if h.ed.title {
        let _ = write!(
            o,
            "          <label class=\"show-if-editing ic-Label\">Title\n            <input class=\"ic-Input labeled-error\" type=\"text\" name=\"user_profile[title]\" value=\"{title}\">\n          </label>\n"
        );
    } else {
        let _ = write!(o, "          <span class=\"show-if-editing\">{title}</span>\n");
    }
    o.push_str("      </div>\n");
    if show_pronunciation {
        o.push_str("        <div class=\"hide-if-editing\">\n          <h3 class=\"profileHeader\">Name Pronunciation</h3>\n");
        match h.pronunciation.filter(|p| !p.trim().is_empty()) {
            Some(p) => {
                let _ = write!(o, "            <p id=\"name_pronunciation\">{}</p>\n", html_esc(p));
            }
            None => o.push_str("            <p id=\"name_pronunciation_empty_message\">No name pronunciation provided</p>\n"),
        }
        o.push_str("        </div>\n");
    }
    let no_services = "<p>No registered services, you can add some on the <a href=\"/profile/settings\">settings</a> page.</p>";
    let _ = write!(
        o,
        "      <div class=\"show-if-editing edit-contact-methods\">\n        <h3 class=\"profileHeader\">Contact</h3>\n          {no_services}\n      </div>\n      <div class=\"hide-if-editing\">\n        <h3 class=\"profileHeader\">Contact</h3>\n          {no_services}\n      </div>\n"
    );
    o.push_str("      <div>\n        <div class=\"hide-if-editing\">\n          <h3 id=\"profile_bio_label\" class=\"profileHeader\">Biography</h3>\n");
    match h.bio.filter(|b| !b.is_empty()) {
        Some(b) => {
            let formatted = format_message_plain(b).ok_or(Fallback("profile#show bio with links"))?;
            let _ = write!(o, "            <div id=\"biography\">{formatted}</div>\n");
        }
        None => o.push_str("            <p id=\"biography_empty_message\">No biography has been added</p>\n"),
    }
    o.push_str("        </div>\n");
    if h.ed.bio {
        let _ = write!(
            o,
            "          <div class=\"show-if-editing\">\n            <label class=\"ic-Label\">Biography\n              <textarea class=\"ic-Input labeled-error\" id=\"profile_bio\" name=\"user_profile[bio]\" aria-labelledby=\"profile_bio_label\">{}</textarea>\n            </label>\n          </div>\n",
            html_esc(h.bio.unwrap_or(""))
        );
    }
    o.push_str("      </div>\n      <div>\n      </div>\n");
    let mut link_list = String::new();
    if h.links.is_empty() {
        link_list.push_str("            <p id=\"links_empty_message\">No links have been added</p>\n");
    } else {
        link_list.push_str("            <ul class=\"profileLink\">\n");
        for l in h.links {
            let _ = write!(
                link_list,
                "                <li class=\"profileLink__Item\">\n                  <i class=\"icon-link\" role=\"presentation\"></i>\n                  <a href=\"{}\">{}</a>\n                </li>\n",
                html_esc(&add_uri_scheme_name(l.url.as_deref().unwrap_or(""))),
                html_esc(l.title.as_deref().unwrap_or(""))
            );
        }
        link_list.push_str("            </ul>\n");
    }
    let _ = write!(o, "      <div class=\"profile_links\">\n        <h3 class=\"profileHeader\">Links</h3>\n        <div class=\"hide-if-editing\">\n{link_list}        </div>\n");
    if h.ed.links {
        o.push_str("          <input type=\"hidden\" name=\"delete_links\" value=\"1\">\n          <div class=\"show-if-editing\">\n            <table id=\"edit_links_table\">\n              <thead>\n              <th scope=\"col\">Title</th>\n              <th></th>\n              <th scope=\"col\">URL</th>\n              </thead>\n              <tbody id=\"profile_link_fields\"></tbody>\n            </table>\n            <button data-event=\"addLinkField\" class=\"btn btn-small\">Add another link</button>\n          </div>\n");
    } else {
        let _ = write!(o, "          <div class=\"show-if-editing\">\n{link_list}          </div>\n");
    }
    o.push_str("      </div>\n");
    if h.ed.profile {
        o.push_str("        <div class=\"form-actions no-margin-bottom show-if-editing\">\n          <button data-event=\"cancelEditProfile\" class=\"btn\">Cancel</button>\n          <button class=\"btn btn-primary\">Save Profile</button>\n        </div>\n");
    }
    o.push_str("    </div>\n  </div>\n</form>\n    </div>\n    <div  class=\"button-area-block\">\n");
    if h.ed.profile && !h.can_manage_root {
        o.push_str("        <button data-event=\"editProfile\" class=\"hide-if-editing Button \"><i class=\"icon-edit\"></i> Edit Profile</button>\n        <button data-event=\"cancelEditProfile\" class=\"show-if-editing Button\">\n            <i class=\"icon-edit\"></i>\n          Cancel Editing</button>\n");
    } else if h.ed.profile {
        // the owner's own profile: no "Act as User" item
        let _ = write!(
            o,
            "          <div class=\"al-dropdown__container\">\n            <a class=\"al-trigger btn\" role=\"button\" href=\"#\" id=\"profileDropdown\">\n              <i class=\"icon-more\" role=\"presentation\"></i>\n              <span class=\"screenreader-only\">More</span>\n            </a>\n            <ul aria-labeledby=\"profileDropdown\" class=\"al-options\" role=\"menu\" tabindex=\"0\" aria-hidden=\"true\" aria-expanded=\"false\" >\n              <li class=\"hide-if-editing\"><a data-event=\"editProfile\" role=\"menuitem\">Edit Profile</a></li>\n              <li class=\"show-if-editing\"><a data-event=\"cancelEditProfile\" role=\"menuitem\">Cancel Editing</a></li>\n              <li><a href=\"/users/{}\"role=\"menuitem\">Account Details</a></li>\n            </ul>\n          </div>\n",
            h.user.id
        );
    }
    o.push_str("    </div>\n  </div>\n");
    Ok(o)
}

/// `add_uri_scheme_name`: prefix `http://` unless the link has a scheme.
fn add_uri_scheme_name(url: &str) -> String {
    let has_scheme = url.split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty() && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    if has_scheme { url.to_string() } else { format!("http://{url}") }
}

/// Text twitter-text might linkify (`format_message` would add `<a>` tags).
fn may_contain_url(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    if lower.contains("://") || lower.contains("www.") || !s.is_ascii() {
        return true;
    }
    let b = lower.as_bytes();
    (1..b.len().saturating_sub(1))
        .any(|i| b[i] == b'.' && b[i - 1].is_ascii_alphanumeric() && b[i + 1].is_ascii_alphanumeric())
}

/// `HtmlTextHelper#format_message(text).first` for text with no links.
fn format_message_plain(s: &str) -> Option<String> {
    if may_contain_url(s) {
        return None;
    }
    let msg = html_esc(s).replace("\r\n", "\n").replace('\n', "<br/>\r\n");
    let mut lines: Vec<&str> = msg.split('\n').collect();
    while lines.last() == Some(&"") {
        lines.pop();
    }
    let clump = |q: &[&str]| {
        format!(
            "<div class='quoted_text_holder'><a href='#' class='show_quoted_text_link'>show quoted text</a><div class='quoted_text' style='display: none;'>{}</div></div>",
            q.join("\n")
        )
    };
    let mut out: Vec<String> = Vec::new();
    let mut quote: Vec<&str> = Vec::new();
    for line in lines {
        if line.starts_with("&gt;") || line.starts_with('>') {
            quote.push(line);
        } else {
            if !quote.is_empty() {
                out.push(clump(&quote));
                quote.clear();
            }
            out.push(line.to_string());
        }
    }
    if !quote.is_empty() {
        out.push(clump(&quote));
    }
    Some(out.join("\n"))
}

fn html_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn service_enabled(allowed_services: Option<&str>, svc: &str) -> bool {
    let default_on = matches!(svc, "google_drive" | "google_docs_previews" | "diigo");
    let Some(raw) = allowed_services.filter(|s| !s.trim().is_empty()) else {
        return default_on;
    };
    let parts: Vec<&str> = raw.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return default_on;
    }
    if svc == "none" {
        return parts.iter().any(|&p| p == "none");
    }
    if parts.iter().any(|&p| p == "none") {
        return false;
    }
    let hardcoded = !parts[0].starts_with('+') && !parts[0].starts_with('-');
    if hardcoded {
        parts.contains(&svc)
    } else {
        let plus = format!("+{svc}");
        let minus = format!("-{svc}");
        let mut on = default_on;
        for p in parts {
            if p == plus {
                on = true;
            } else if p == minus {
                on = false;
            }
        }
        on
    }
}

fn parse_yaml_hash(raw: Option<&str>) -> Vec<(Yaml, Yaml)> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    match yaml::decode(s) {
        Ok(Yaml::Hash(e)) | Ok(Yaml::HashWithIndifferentAccess(e)) => e,
        _ => Vec::new(),
    }
}

fn yget<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(v),
        _ => None,
    })
}

/// `Account#password_policy`: `PasswordPolicy.default_policy.merge(settings[:password_policy] || {})`
fn account_password_policy_entries(settings_yaml: Option<&str>) -> Result<Vec<(String, Value)>, Fallback> {
    let entries = parse_yaml_hash(settings_yaml);
    let mut out: Vec<(String, Value)> = vec![
        ("minimum_character_length".into(), json!("8")),
        ("maximum_login_attempts".into(), json!("10")),
    ];
    if let Some(Yaml::Hash(pp) | Yaml::HashWithIndifferentAccess(pp)) = yget(&entries, "password_policy") {
        for (k, v) in pp {
            let ks = match k {
                Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                _ => continue,
            };
            let jv = crate::api::raised::yaml_as_json(v)?;
            if let Some(slot) = out.iter_mut().find(|(ek, _)| ek == &ks) {
                slot.1 = jv;
            } else {
                out.push((ks, jv));
            }
        }
    }
    Ok(out)
}

fn password_policy_json(entries: &[(String, Value)]) -> Value {
    let mut m = Map::new();
    for (k, v) in entries {
        m.insert(k.clone(), v.clone());
    }
    Value::Object(m)
}


/// `I18nTimeZone#keyify`: `name.gsub(/(\W|\s|-)/, "").underscore`.
fn tz_keyify(name: &str) -> String {
    let squashed: Vec<char> = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    // `ActiveSupport::Inflector.underscore`
    let mut out = String::new();
    for (i, &c) in squashed.iter().enumerate() {
        if c.is_uppercase() && i > 0 {
            let prev = squashed[i - 1];
            let next_lower = squashed.get(i + 1).is_some_and(|n| n.is_lowercase());
            if prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower) {
                out.push('_');
            }
        }
        out.extend(c.to_lowercase());
    }
    out
}

fn url_encode_query_val(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

pub(crate) async fn settings_page(mut req: Req, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    // the page's strings are in `shell.locale` (`⟦⟧` runs resolved below)
    req.ctx.localized = true;
    let shell = Shell::load_k5(&req).await?;
    settings_page_with_shell(req, shell, headers).await
}

async fn settings_page_with_shell(req: Req, mut shell: Shell, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    if shell.fake_student() {
        return super::reject_student_view_page(&req, &shell, &headers).await;
    }
    // `require_password_session`
    if req.ctx.session.as_ref().is_some_and(|s| s.used_remember_me_token) {
        return super::password_session_redirect(&req, &headers, &shell.locale);
    }

    let l = shell.locale.clone();
    let l = l.as_str();

    // `@user.dismiss_bouncing_channel_message!`: the layout already sees
    // the dismissed preference; the save runs once the page has rendered,
    // so a later fallback never leaves Rails a second write.
    let dismissed_prefs = if shell.prefs.truthy("show_bouncing_channel_message") {
        let raw = canvas_db::accounts_ext_rows::user_preferences_yaml(req.ctx.app.db.default_pool(), shell.user.id).await?;
        let mut pairs = parse_yaml_hash(raw.as_deref());
        match pairs
            .iter_mut()
            .find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "show_bouncing_channel_message"))
        {
            Some((_, v)) => *v = Yaml::Bool(false),
            None => pairs.push((Yaml::Symbol("show_bouncing_channel_message".into()), Yaml::Bool(false))),
        }
        let dumped = yaml::encode(&Yaml::Hash(pairs));
        shell.prefs = Settings::parse(Some(&dumped));
        Some(dumped)
    } else {
        None
    };

    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let root_id = shell.root.id;
    let now = req.ctx.clock.now_naive();

    let Some(user) = db::find_user_for_profile_settings(pool, me).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let has_otp = user.otp_secret_key_enc.is_some();

    // Load channels, active pseudonyms, services, and visible access tokens
    let channels = db::list_unretired_channels_full(pool, me).await?;
    let pseudonyms = db::list_active_pseudonyms_for_settings(pool, me).await?;
    // `User#mfa_settings(pseudonym_hint: @current_pseudonym)`:
    // 0 = disabled, 1 = optional, 2 = required
    let mut mfa_level: u8 = 0;
    for p in &pseudonyms {
        if Settings::parse(p.auth_settings.as_deref()).truthy("mfa_required") {
            mfa_level = 2;
            break;
        }
        let p_settings = Settings::parse(p.account_settings.as_deref());
        match p_settings.word("mfa_settings").unwrap_or("disabled") {
            "required" => {
                mfa_level = 2;
                break;
            }
            "optional" => mfa_level = mfa_level.max(1),
            "required_for_admins" => {
                if p.account_id == root_id || p.account_id == shell.site_admin {
                    let is_acct_admin = shell.facts.account_users.iter().any(|au| {
                        au.user == UserId(me)
                            && au.active
                            && (au.account == AccountId(p.account_id)
                                || shell
                                    .facts
                                    .accounts
                                    .get(&au.account)
                                    .and_then(|a| a.root)
                                    == Some(AccountId(p.account_id)))
                    });
                    mfa_level = mfa_level.max(if is_acct_admin { 2 } else { 1 });
                } else {
                    return Err(Fallback("profile#settings cross-account mfa required_for_admins"));
                }
            }
            _ => {}
        }
    }

    let user_services = db::list_user_services(pool, me, None, false).await?;
    if !user_services.is_empty() {
        return Err(Fallback("profile#settings non-empty user_services"));
    }

    // `_access_token` rows, in `user.access_tokens`' unordered scan order
    let tokens = canvas_db::users_profile_form::settings_tokens(pool, me).await?;
    let now_naive = req.ctx.clock.now_naive();
    let zone = shell.zone()?;

    let is_registered = user.workflow_state == "registered";
    let real_user_id = req
        .ctx
        .login
        .as_ref()
        .and_then(|l| l.real.as_ref().map(|r| r.user.id));
    let logged_in_user_id = real_user_id.unwrap_or(me);

    // Load serializer Rows + Policy for exact permission & PROFILE JSON parity
    let need = Need {
        users: vec![me],
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, root_id).await?;
    let mut pscope = rows.policy_scope(Some(me), root_id);
    if !pscope.accounts.contains(&AccountId(shell.site_admin)) {
        pscope.accounts.push(AccountId(shell.site_admin));
    }
    for p in &pseudonyms {
        if !pscope.accounts.contains(&AccountId(p.account_id)) {
            pscope.accounts.push(AccountId(p.account_id));
        }
    }
    if logged_in_user_id != me && !pscope.users.contains(&UserId(logged_in_user_id)) {
        pscope.users.push(UserId(logged_in_user_id));
    }
    let facts = load_groups(pool, &pscope).await?;
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);

    let root_target = Target::account(&fenv, root_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let user_acct_id = pseudonyms
        .first()
        .map(|p| p.account_id)
        .unwrap_or(facts.default_account.0);
    let user_acct_target = Target::account(&fenv, user_acct_id)
        .await
        .map_err(crate::api::raised::db_err)?;

    let fe = |t: Target, flag: &'static str| {
        let env_ref = &fenv;
        async move {
            env_ref.feature_enabled(&t, flag).await.map_err(Fallback::from)
        }
    };
    let fa = |t: Target, flag: &'static str| {
        let env_ref = &fenv;
        async move {
            env_ref.feature_allowed(&t, flag).await.map_err(Fallback::from)
        }
    };

    let slack_ff = fe(user_acct_target.clone(), "slack_notifications").await?;
    let new_user_tutorial_ff = fe(root_target.clone(), "new_user_tutorial").await?;
    let epub_export_allowed = fa(root_target.clone(), "epub_export").await?;
    let self_service_merge_ff = fe(root_target.clone(), "self_service_user_merge").await?;
    let inbox_opt_out_ff = fe(root_target.clone(), "allow_opt_out_of_inbox").await?;
    let google_drive_ff = fe(root_target.clone(), "google_drive").await?;
    let diigo_ff = fe(root_target.clone(), "diigo").await?;

    // Permissions via Policy
    let (
        can_read_sis,
        can_read_email,
        can_manage_courses_admin,
        can_gen_pairing_code,
        can_manage_user_details,
        can_manage_user_details_real,
        sa_can_read,
        sa_can_self_token,
        can_create_tokens_admin,
        can_delete_tokens,
        pseudonym_can_delete,
    ) = pflags
        .settle(&fenv, |flags| {
            let p = Policy::new(&facts, flags, now);
            let u = &p.facts.users[&UserId(me)];
            let r = p.account(AccountId(root_id));
            let sa = p.account(AccountId(shell.site_admin));
            let read_sis = p.grants(u, Some(UserId(me)), "read_sis")
                || p.grants(r, Some(UserId(me)), "read_sis");
            let read_email = p.grants(u, Some(UserId(me)), "read_email_addresses");
            let manage_courses = p.grants(r, Some(UserId(me)), "manage_courses_admin");
            let pairing = p.grants(u, Some(UserId(me)), "generate_observer_pairing_code");
            let manage_details = p.grants(u, Some(UserId(me)), "manage_user_details");
            let manage_details_real = real_user_id
                .is_some_and(|ru| p.grants(u, Some(UserId(ru)), "manage_user_details"));
            let sa_read = p.grants(sa, Some(UserId(logged_in_user_id)), "read");
            let sa_self_tok = p.grants(
                sa,
                Some(UserId(logged_in_user_id)),
                "site_admin_self_token_create",
            );
            // `self.user.check_accounts_right?(logged_in_user, :create_access_tokens)`
            let acc_create_tok = p.grants(r, Some(UserId(logged_in_user_id)), "create_access_tokens");
            // `access_token.grants_right?(logged_in_user, :delete)`
            let del_tok = logged_in_user_id == me
                || crate::routes::auth::user_check_accounts_right(
                    &p,
                    me,
                    logged_in_user_id,
                    "delete_access_tokens",
                );
            let p_del: Vec<bool> = pseudonyms
                .iter()
                .map(|ps| {
                    let pa = p.account(AccountId(ps.account_id));
                    let can_upd = p.grants(pa, Some(UserId(me)), "manage_user_logins")
                        && p.grants(u, Some(UserId(me)), "read");
                    if ps.sis_user_id.is_some() {
                        can_upd && p.grants(pa, Some(UserId(me)), "manage_sis")
                    } else {
                        can_upd
                    }
                })
                .collect();
            (
                read_sis,
                read_email,
                manage_courses,
                pairing,
                manage_details,
                manage_details_real,
                sa_read,
                sa_self_tok,
                acc_create_tok,
                del_tok,
                p_del,
            )
        })
        .await.map_err(Fallback::from)?;

    let token_rows: String = tokens
        .iter()
        .map(|t| access_token_row(t, &req.base_url(), &zone, now_naive, l, can_delete_tokens, real_user_id.is_some()))
        .collect();

    // `AccessToken` create/update permission for `logged_in_user` on `@current_user`'s temp_record
    let can_manage_own_tokens = !(sa_can_read && !sa_can_self_token);
    let limit_pat = shell.root_settings.truthy("limit_personal_access_tokens");
    let restrict_pat_students = shell
        .root_settings
        .truthy("restrict_personal_access_tokens_from_students");
    let user_only_student_or_obs = if restrict_pat_students {
        db::user_only_student_or_observer_in_root(pool, me, root_id).await?
    } else {
        false
    };
    let allow_token_creation = if logged_in_user_id == me {
        if !can_manage_own_tokens {
            false
        } else if (!limit_pat && !user_only_student_or_obs) || can_create_tokens_admin {
            true
        } else {
            false
        }
    } else {
        can_create_tokens_admin
    };
    let can_update_tokens = allow_token_creation;

    let DetailsEditable {
        name: can_edit_name,
        profile: can_edit_profile,
        bio: can_edit_bio,
        title: can_edit_title,
        links: can_edit_profile_links,
        channels: can_edit_channels,
        avatar: can_edit_avatar,
    } = details_editable(&pseudonyms, user.avatar_state.as_deref());

    let origin = req.base_url();
    let can_add_pronouns = shell.root_settings.truthy("can_add_pronouns");
    let mut profile_json = profile_core_json(ProfileCore {
        req: &req,
        pflags: &mut pflags,
        fenv: &fenv,
        facts: &facts,
        rows: &rows,
        me,
        root_id,
        now,
        can_read_sis,
        can_read_email,
        time_zone: user.time_zone.as_deref(),
        uuid: user.uuid.as_deref(),
        lti_context_id: user.lti_context_id.as_deref(),
        locale: l,
        user_locale: shell.user.locale.as_deref(),
        can_add_pronouns,
        pronouns: user.pronouns.as_deref(),
    })
    .await?;
    // `profile_data` additions
    profile_json.insert("can_edit_name".into(), Value::Bool(can_edit_name));
    profile_json.insert("can_edit_bio".into(), Value::Bool(can_edit_bio));
    profile_json.insert("can_edit_title".into(), Value::Bool(can_edit_title));
    profile_json.insert("can_edit_profile_links".into(), Value::Bool(can_edit_profile_links));
    profile_json.insert("can_edit".into(), Value::Bool(can_edit_profile));
    profile_json.insert("can_edit_channels".into(), Value::Bool(can_edit_channels));
    profile_json.insert("can_edit_avatar".into(), Value::Bool(can_edit_avatar));
    let mut known_user = known_user_json(pool, me, can_add_pronouns, l).await?;
    // `known_user` is read after the dismissal's save
    if let (Some(d), Some(user)) = (&dismissed_prefs, known_user.get_mut("user")) {
        let prefs = crate::api::raised::yaml(d)?;
        user["preferences"] = crate::api::raised::yaml_as_json(&prefs)?;
        user["updated_at"] = json!(super::model_json::ts(req.ctx.clock.now_naive()));
    }
    profile_json.insert("known_user".into(), known_user);
    profile_json.insert("common_contexts".into(), json!([]));

    // Split channels
    let email_channels: Vec<&db::ProfileChannelRow> = channels
        .iter()
        .filter(|c| c.path_type == "email")
        .collect();
    let sms_channels: Vec<&db::ProfileChannelRow> = channels
        .iter()
        .filter(|c| c.path_type == "sms")
        .collect();
    let other_channels: Vec<&db::ProfileChannelRow> = channels
        .iter()
        .filter(|c| c.path_type != "email")
        .collect();
    let default_email = email_channels.first().copied();

    // Password pseudonyms: `@pseudonyms.reject(&:managed_password?)`
    let mut password_pseudonyms: Vec<&db::ProfilePseudonymRow> = Vec::new();
    for p in &pseudonyms {
        let managed = if let Some(ref at) = p.auth_type {
            at != "canvas"
        } else {
            p.sis_user_id.is_some() && p.account_has_non_canvas_auth
        };
        if !managed {
            password_pseudonyms.push(p);
        }
    }

    // Folder id (`@user.profile_pics_folder.id`)
    let folder_id = db::get_or_create_profile_pics_folder(pool, me, root_id, now).await?;

    // Password policies
    let root_policy_entries = account_password_policy_entries(shell.root.settings.as_deref())?;
    let mut password_policies_map = Map::new();
    for p in &password_pseudonyms {
        let pe = account_password_policy_entries(p.account_settings.as_deref())?;
        password_policies_map.insert(p.id.to_string(), password_policy_json(&pe));
    }

    // Additional ENV flags
    let is_default_account = root_id == facts.default_account.0;
    let user_is_only_student = db::user_has_only_student_enrollments(pool, me, root_id).await?;
    let show_tutorial_ff = if new_user_tutorial_ff {
        db::user_has_participating_instructor_courses(pool, me).await?
    } else {
        false
    };
    let mut register_cc_tabs = vec!["email"];
    if slack_ff {
        register_cc_tabs.push("slack");
    }
    let google_drive_oauth_url = format!(
        "{origin}/oauth?return_to={}&service=google_drive",
        url_encode_query_val(&format!("{origin}/profile/settings"))
    );

    let mut env = Map::new();
    env.insert(
        "enable_gravatar".into(),
        Value::Bool(shell.root_settings.not_false("enable_gravatar")),
    );
    env.insert("register_cc_tabs".into(), json!(register_cc_tabs));
    env.insert("is_default_account".into(), Value::Bool(is_default_account));
    env.insert("google_drive_oauth_url".into(), Value::String(google_drive_oauth_url));
    env.insert("user_is_only_student".into(), Value::Bool(user_is_only_student));
    env.insert("PERMISSIONS".into(), json!({ "can_update_tokens": can_update_tokens }));
    env.insert("NEW_USER_TUTORIALS_ENABLED_AT_ACCOUNT".into(), Value::Bool(show_tutorial_ff));
    env.insert("CONTEXT_BASE_URL".into(), Value::String(format!("/users/{me}")));
    env.insert("folder_id".into(), json!(folder_id));
    env.insert("PASSWORD_POLICY".into(), password_policy_json(&root_policy_entries));
    env.insert("PASSWORD_POLICIES".into(), Value::Object(password_policies_map));
    env.insert("PROFILE".into(), Value::Object(profile_json));
    env.insert("crowdsourced_locales".into(), json!(CROWDSOURCED_LOCALES));

    // Image assets
    let asset_manifest = assets::get().map_err(Fallback)?;
    let delete_img = asset_manifest
        .url_for("images/delete.png")
        .unwrap_or_else(|| "/images/delete.png".to_string());
    let delete_circle_img = asset_manifest
        .url_for("images/delete_circle.png")
        .unwrap_or_else(|| "/images/delete_circle.png".to_string());
    let gdrive_img = asset_manifest
        .url_for("images/google_drive_icon.png")
        .unwrap_or_else(|| "/images/google_drive_icon.png".to_string());
    let diigo_img = asset_manifest
        .url_for("images/diigo_icon.png")
        .unwrap_or_else(|| "/images/diigo_icon.png".to_string());

    // ---- Right side ----
    let right_side = if is_registered {
        let mut rs = String::with_capacity(4096);
        let edit_inst_email = shell.root_settings.not_false("edit_institution_email");
        let single_cls = if email_channels.len() <= 1 { "single" } else { "" };
        let _ = write!(
            rs,
            r#"<h2>⟦profile.ways_to_contact.headers.ways_to_contact⟧Ways to Contact⟦/⟧</h2>
<div>
  <table class="{single_cls} channel_list email_channels ic-Table ic-Table--condensed">
    <thead>
      <tr>
        <th>⟦⟧Email Addresses⟦/⟧</th>
        <th><span class="screenreader-only">⟦⟧Set Email as Default⟦/⟧</span></th>
        <th><span class="screenreader-only">⟦⟧Email Actions⟦/⟧</span></th>
      </tr>
    </thead>
"#
        );
        for c in &email_channels {
            let is_default = default_email.is_some_and(|d| d.id == c.id);
            let is_unconfirmed = c.workflow_state == "unconfirmed";
            let is_bouncing = c.bounce_count > 0 && c.bounce_count >= 5;
            let pid_str = c.pseudonym_id.map(|id| id.to_string()).unwrap_or_default();
            let row_pid_str = pseudonyms
                .iter()
                .find(|p| p.unique_id.eq_ignore_ascii_case(&c.path))
                .map(|p| p.id.to_string())
                .unwrap_or_default();
            let path_esc = html_esc(&c.path);
            let _ = write!(
                rs,
                r#"    <tr class="channel {} {} pseudonym_{row_pid_str}" id="channel_{}">
      <th scope="row">
"#,
                if is_default { "default" } else { "" },
                if is_unconfirmed { "unconfirmed" } else { "" },
                c.id,
            );
            if is_unconfirmed {
                let _ = writeln!(
                    rs,
                    r##"          <a href="#" class="path email_channel contact_channel_path ellipsis" title="{path_esc}">{path_esc}</a>"##
                );
            } else {
                let _ = writeln!(
                    rs,
                    r#"          <p class="path email_channel contact_channel_path ellipsis">{path_esc}</p>"#
                );
            }
            let _ = write!(
                rs,
                r#"      </th>
      <td class="email_meta">
        <a href="{origin}/profile" class="default_link no-hover" aria-label="⟦⟧Set default email address⟦/⟧" >
          <i class="icon-star standalone-icon" alt="⟦⟧Set email address as default⟦/⟧" aria-hidden="true" title="⟦⟧Set email address as default⟦/⟧"></i>
"#,
                origin = html_esc(&origin),
            );
            if is_default {
                rs.push_str(r#"            <span class="screenreader-only default_label">⟦⟧This is the default email address⟦/⟧</span>"#);
            } else {
                rs.push_str(r#"            <span class="screenreader-only">⟦⟧Set as default email address⟦/⟧</span>"#);
            }
            rs.push('\n');
            if is_unconfirmed {
                rs.push_str(
                    r#"            <span class="screenreader-only">⟦⟧This email address is unconfirmed⟦/⟧</span>
            <i class="icon-warning standalone-icon" alt="" aria-hidden="true"></i>
"#,
                );
            }
            rs.push_str(
                r#"        </a>
        <span class="screenreader-only unconfirmed_text">⟦⟧This email address is unconfirmed⟦/⟧</span>
      </td>
      <td class="email_actions">
        <span class="hidden_for_single">
"#,
            );
            if is_unconfirmed && (can_manage_user_details || can_manage_user_details_real) {
                if let Some(ref code) = c.confirmation_code {
                    let _ = writeln!(
                        rs,
                        r#"              <a href="{}/register/{}" class="confirm_channel_link no-hover" aria-label="⟦profile.ways_to_contact.titles.confirm_email_address_aria_label⟧Confirm Email Address⟦/⟧"><i class="icon-check standalone-icon" alt="⟦profile.ways_to_contact.titles.confirm_email_address_alt⟧Confirm Email Address⟦/⟧" title="⟦profile.ways_to_contact.titles.confirm_email_address⟧Confirm Email Address⟦/⟧"></i></a>"#,
                        html_esc(&origin),
                        html_esc(code),
                    );
                }
            }
            if can_edit_channels {
                let is_imported = c.pseudonym_id.is_some()
                    && pseudonyms
                        .iter()
                        .any(|p| p.id == c.pseudonym_id.unwrap() && p.sis_batch_id.is_some());
                if edit_inst_email || !is_imported {
                    let _ = writeln!(
                        rs,
                        r#"              <a href="{}/communication_channels/{}" class="delete_channel_link no-hover" aria-label="⟦⟧Remove email address⟦/⟧" ><i class="icon-trash standalone-icon" alt="⟦⟧Remove email address⟦/⟧" title="⟦⟧Remove email address⟦/⟧"></i></a>"#,
                        html_esc(&origin),
                        c.id,
                    );
                }
                rs.push_str(
                    r#"            <span class="screenreader-only cant_delete_default_text">⟦⟧You cannot remove your default email address⟦/⟧</span>
"#,
                );
            }
            if c.workflow_state == "active" && self_service_merge_ff && c.has_merge_candidates {
                if let Some(ref code) = c.confirmation_code {
                    let _ = writeln!(
                        rs,
                        r#"            <a href="{}/register/{}" class="merge_users_link no-hover" aria-label="⟦profile.ways_to_contact.titles.merge_users_aria_label⟧Another user has the same email address.  Click here to combine user accounts.⟦/⟧"><i class="icon-group-new standalone-icon" alt="⟦profile.ways_to_contact.titles.merge_users_alt⟧Another user has the same email address.  Click here to combine user accounts.⟦/⟧" title="⟦profile.ways_to_contact.titles.merge_users⟧Another user has the same email address.  Click here to combine user accounts.⟦/⟧"></i></a>"#,
                        html_esc(&origin),
                        html_esc(code),
                    );
                }
            }
            let _ = write!(
                rs,
                r#"          <span class="pseudonym_id" style="display: none;">{pid_str}</span>
          <span class="channel_id" style="display: none;">{}</span>
          <span class="user_id" style="display: none;">{}</span>
        </span>
"#,
                c.id, c.user_id,
            );
            if is_bouncing {
                rs.push_str(
                    r#"          <span class="bouncing-channel" data-tooltip="left" title="⟦profile.ways_to_contact.bouncing_email⟧Canvas was unable to send email to this address. Please ensure the address is correct to continue receiving email from Canvas.⟦/⟧" aria-label="⟦profile.ways_to_contact.bouncing_email⟧Canvas was unable to send email to this address. Please ensure the address is correct to continue receiving email from Canvas.⟦/⟧">
            <i class="text text-warning icon-warning"></i>
          </span>
"#,
                );
            }
            if c.bounce_count > 0 && (can_manage_user_details || can_manage_user_details_real) {
                let _ = writeln!(
                    rs,
                    r#"          <a href="{}/api/v1/users/{}/communication_channels/{}/reset_bounce_count" class="reset_bounce_count_link no-hover" aria-label="⟦⟧Reset this email address&#39;s bounce count⟦/⟧"> <i class="icon-refresh standalone-icon" alt="⟦⟧Reset this email address&#39;s bounce count⟦/⟧" title="⟦⟧Reset this email address&#39;s bounce count⟦/⟧"></i></a>"#,
                    html_esc(&origin),
                    c.user_id,
                    c.id,
                );
            }
            rs.push_str("      </td>\n    </tr>\n");
        }
        // Blank email template row
        let _ = write!(
            rs,
            r##"  <tr class="channel blank unconfirmed" style="display: none;">
    <th scope="row">
      <a href="#" class="path email_channel contact_channel_path ellipsis" title="">&nbsp;</a>
    </th>
    <td class="email_meta">
      <a href="{origin}/about/{me}" class="default_link no-hover"><i class="icon-star standalone-icon" title="⟦profile.ways_to_contact.titles.default_email_address⟧Default email address⟦/⟧"></i></a>
      <span class="screenreader-only unconfirmed_text">⟦⟧This email address is unconfirmed⟦/⟧</span>
    </td>
    <td class="email_actions hidden_for_single">
"##,
            origin = html_esc(&origin),
        );
        if can_edit_channels {
            let _ = writeln!(
                rs,
                r#"        <a href="{}/communication_channels/%7B%7B%20channel_id%20%7D%7D" class="delete_channel_link no-hover" aria-label="⟦⟧Remove email address⟦/⟧"><i class="icon-trash standalone-icon" alt="⟦⟧Remove email address⟦/⟧" title="⟦⟧Remove email address⟦/⟧"></i></a>"#,
                html_esc(&origin),
            );
        }
        rs.push_str(
            r#"      <span class="pseudonym_id" style="display: none;">&nbsp;</span>
      <span class="channel_id" style="display: none;">&nbsp;</span>
      <span class="user_id" style="display: none;">&nbsp;</span>
    </td>
  </tr>
"#,
        );
        if can_edit_channels {
            rs.push_str(
                r##"    <tr>
      <td colspan="3" style="text-align: center;">
        <a href="#" class="add_email_link icon-add" title="⟦⟧Add Email Address⟦/⟧" aria-label="⟦⟧Add Email Address⟦/⟧">⟦profile.ways_to_contact.links.add_email_address⟧Email Address⟦/⟧</a>
      </td>
    </tr>
"##,
            );
        }
        rs.push_str(
            r#"</table>
<div class="content-box-mini">
  <table class="channel_list other_channels ic-Table ic-Table--condensed">
    <thead>
      <tr>
        <th>⟦profile.ways_to_contact.headers.other_contact⟧Other Contacts⟦/⟧</th>
        <th colspan='2'>⟦profile.ways_to_contact.headers.contact_type⟧Type⟦/⟧</th>
      </tr>
    </thead>
    <tbody>
"#,
        );
        for c in &other_channels {
            let is_unconfirmed = c.workflow_state == "unconfirmed";
            let pid_str = c.pseudonym_id.map(|id| id.to_string()).unwrap_or_default();
            let desc = if c.path_type == "push" {
                "For All Devices"
            } else {
                c.path.as_str()
            };
            let _ = write!(
                rs,
                r#"      <tr class="channel {} pseudonym_{pid_str}" id="channel_{}">
        <td>
"#,
                if is_unconfirmed { "unconfirmed" } else { "" },
                c.id,
            );
            if c.path_type == "push" || (c.path_type == "sms" && !is_unconfirmed) {
                let _ = writeln!(
                    rs,
                    r#"            <div class="path contact_channel_path ellipsis">{}</div>"#,
                    html_esc(desc),
                );
            } else {
                let _ = writeln!(
                    rs,
                    r##"            <a href="#" class="path contact_channel_path ellipsis">{}</a>"##,
                    html_esc(desc),
                );
            }
            let _ = write!(
                rs,
                r#"        </td>
        <td>{}</td>
        <td style="padding: 0; text-align: center;">
"#,
                html_esc(&c.path_type),
            );
            if is_unconfirmed && (can_manage_user_details || can_manage_user_details_real) {
                if let Some(ref code) = c.confirmation_code {
                    let _ = writeln!(
                        rs,
                        r#"              <a href="{}/register/{}" class="confirm_channel_link no-hover"><i class="icon-check standalone-icon" aria-hidden="true" title="⟦⟧Confirm contact method⟦/⟧"></i><span class="screenreader-only">⟦⟧Confirm contact method⟦/⟧</span></a>"#,
                        html_esc(&origin),
                        html_esc(code),
                    );
                }
            }
            if can_edit_channels && user.otp_communication_channel_id != Some(c.id) {
                let _ = writeln!(
                    rs,
                    r#"              <a href="{}/communication_channels/{}" class="delete_channel_link no-hover"><i class="icon-trash standalone-icon" title="⟦⟧Remove contact method⟦/⟧" aria-hidden="true"></i><span class="screenreader-only">⟦⟧Remove contact method⟦/⟧</span></a>"#,
                    html_esc(&origin),
                    c.id,
                );
            }
            let _ = write!(
                rs,
                r#"          <span class="pseudonym_id" style="display: none;">{pid_str}</span>
          <span class="channel_id" style="display: none;">{}</span>
          <span class="user_id" style="display: none;">{}</span>
        </td>
      </tr>
"#,
                c.id, c.user_id,
            );
        }
        rs.push_str(
            r##"    <tr class="channel blank unconfirmed" style="display: none;">
      <td><a href="#" class="path">&nbsp;</a></td>
      <td><span id="communication_text_type">⟦⟧sms⟦/⟧</span></td>
      <td style="padding: 0; text-align: center;">
"##,
        );
        if can_edit_channels {
            let _ = writeln!(
                rs,
                r#"          <a href="{}/communication_channels/%7B%7B%20channel_id%20%7D%7D" class="delete_channel_link no-hover"><i class="icon-trash standalone-icon"></i></a>"#,
                html_esc(&origin),
            );
        }
        rs.push_str(
            r#"        <span class="pseudonym_id" style="display: none;">&nbsp;</span>
        <span class="channel_id" style="display: none;">&nbsp;</span>
        <span class="user_id" style="display: none;">&nbsp;</span>
      </td>
    </tr>
    </tbody>
"#,
        );
        if can_edit_channels {
            rs.push_str(
                r##"      <tfoot>
        <tr>
          <td colspan="3" style="text-align: center;">
            <a href="#" class="add_contact_link icon-add" title="⟦⟧Add Contact Method⟦/⟧" aria-label="⟦⟧Add Contact Method⟦/⟧">⟦profile.ways_to_contact.links.add_contact_method⟧Contact Method⟦/⟧</a>
          </td>
        </tr>
      </tfoot>
"##,
            );
        }
        rs.push_str(
            r#"  </table>
</div>
</div>
<div id="register_communication_mount_point"></div>
<div id="confirm_email_address_mount_point"></div>
<div id="confirm_communication_channel_mount_point"></div>
<div style="display: none;" id="select_templates">
  <select class="email_select contact_select" name="channel_id">
"#,
        );
        if email_channels.is_empty() {
            rs.push_str("    <option value=\"\">⟦profile.email_select.default_email_option⟧[Select Email]⟦/⟧</option>\n");
        }
        for c in &email_channels {
            let _ = writeln!(
                rs,
                r#"    <option class="channel_option_{}" value="{}" >{}</option>"#,
                c.id,
                c.id,
                html_esc(&c.path),
            );
        }
        rs.push_str(
            r#"  <option value="new">⟦profile.email_select.new_email_option⟧New Email Address⟦/⟧</option>
</select>
  <select class="sms_select contact_select" name="channel_id">
"#,
        );
        if sms_channels.is_empty() {
            rs.push_str("      <option value=\"\" class=\"blank_option\">⟦profile.sms_select.default_sms_option⟧[Select Cell]⟦/⟧</option>\n");
        }
        for c in &sms_channels {
            let _ = writeln!(
                rs,
                r#"      <option value="{}" class="channel_option_{}" >{}</option>"#,
                c.id,
                c.id,
                html_esc(&c.path),
            );
        }
        rs.push_str(
            r##"    <option value="new">⟦profile.sms_select.new_sms_option⟧New Cell Number⟦/⟧</option>
  </select>
</div>
  <div>
    <hr />
    <a href="#" class="edit_settings_link btn button-sidebar-wide"><i class="icon-edit" aria-hidden="true"></i> ⟦profile.profile.links.edit_settings⟧Edit Settings⟦/⟧</a>
"##,
        );
        if mfa_level > 0 {
            let mfa_label = if has_otp {
                "⟦profile.profile.links.reconfigure_mfa⟧Reconfigure Multi-Factor Authentication⟦/⟧"
            } else {
                "⟦profile.profile.links.configure_mfa⟧Set Up Multi-Factor Authentication⟦/⟧"
            };
            let _ = writeln!(
                rs,
                r#"      <a href="/login/otp" class="btn button-sidebar-wide"><i class="icon-lock" aria-hidden="true"></i> {mfa_label}</a>"#
            );
        }
        if mfa_level == 1 && has_otp {
            rs.push_str(
                r#"      <a href="/users/self/mfa" class="btn button-sidebar-wide" id="disable_mfa_link"><i class="icon-unlock" aria-hidden="true"></i> ⟦profile.profile.links.disable_mfa⟧Disable Multi-Factor Authentication⟦/⟧</a>"#,
            );
            rs.push('\n');
        }
        if mfa_level > 0 && has_otp {
            rs.push_str(
                r#"        <a href="/users/self/otps" class="btn button-sidebar-wide" id="otp_backup_codes_link" target="_blank"><i class="icon-lock" aria-hidden="true"></i> ⟦profile.profile.links.otp_backup_codes⟧Multi-Factor Authentication Backup Codes⟦/⟧</a>"#,
            );
            rs.push('\n');
        }
        rs.push_str(
            r#"    <a href="/dashboard/data_exports" class="btn button-sidebar-wide"><i class="icon-download" aria-hidden="true"></i> ⟦⟧Download Submissions⟦/⟧</a>
"#,
        );
        // Pairing code button
        let has_student = db::user_has_student_enrollment(pool, me).await?;
        let self_reg = db::account_has_self_registration(pool, root_id).await?;
        if has_student && self_reg && can_gen_pairing_code {
            rs.push_str("      <div id=\"pairing-code\"></div>\n");
        }
        // ePub export button
        let offline_export = shell.root_settings.truthy("enable_offline_web_export");
        if epub_export_allowed && !offline_export {
            rs.push_str(
                r#"        <a class="btn button-sidebar-wide" href="/epub_exports">
          <i class="icon-download" aria-hidden="true"></i> ⟦⟧Download Course Content⟦/⟧
</a>"#,
            );
        }
        rs.push_str("  </div>\n");
        Some(rs)
    } else {
        Some(String::new())
    };

    // ---- Main content ----
    let mut out = String::with_capacity(8192);
    let short_name = shell.user.short_name();
    let full_name = user.name.as_deref().unwrap_or("");
    let sortable_name = user.sortable_name.as_deref().unwrap_or("");

    if service_enabled(shell.root.allowed_services.as_deref(), "avatars") {
        let av_url = &shell.avatar_url;
        if can_edit_avatar {
            let av_state = match user.avatar_state.as_deref() {
                Some(s @ ("none" | "submitted" | "approved" | "locked" | "reported" | "re_reported")) => s,
                _ => "none",
            };
            let _ = write!(
                out,
                r##"    <a class="fs-exclude avatar profile_pic_link {av_state}" style="background-image: url({av_url})" href="#"><span class="screenreader-only">{sr}</span><i class="icon-edit"></i></a>
    <div id="avatar-modal-mount"></div>
"##,
                av_state = html_esc(av_state),
                av_url = html_esc(av_url),
                sr = html_esc(&crate::i18n::t_inferred(l, "Click to change profile picture for %{display_name}", &[("display_name", short_name)])),
            );
        } else {
            let _ = writeln!(
                out,
                r#"    <span class="fs-exclude avatar profile_pic" style="background-image: url({})"><span class="screenreader-only">{}</span></span>"#,
                html_esc(av_url),
                html_esc(short_name),
            );
        }
    }

    let _ = writeln!(
        out,
        r#"<h1 style="padding-top: 0.3em;">{}</h1>"#,
        html_esc(&crate::i18n::t_inferred(
            l,
            "%{user_with_genitive} Settings",
            &[("user", short_name), ("user_with_genitive", &crate::i18n::proper_noun_genitive(l, short_name))]
        )),
    );
    out.push_str("<div class=\"clear\"></div>\n");

    let mut csrf_pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    let _ = getrandom::fill(&mut csrf_pad);
    let csrf_input = if req.ctx.csrf.protect {
        format!(
            r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#,
            html_esc(&canvas_core::csrf::mask(&req.ctx.csrf.token, csrf_pad)),
        )
    } else {
        String::new()
    };

    let _ = write!(
        out,
        r#"<form class="form-inline" id="update_profile_form" style="margin-bottom: 20px;" action="/profile" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" /><input type="hidden" name="_method" value="patch" autocomplete="off" />{csrf_input}
<table class="profile_table">
  <tr>
    <th scope="row"><label for="user_name">⟦:profile.profile.labels.name⟧Full Name⟦/⟧</label></th>
    <td><span {name_id}class="full_name {name_cls}">{fn_esc}</span>
{name_input}      <span id="hints_name" class="edit_or_show_data data_description"><br/>⟦profile.profile.hints.name⟧This name will be used for grading.⟦/⟧</span>
  </tr>
  <tr>
    <th scope="row"><label for="user_short_name">⟦:profile.profile.labels.short_name⟧Display Name⟦/⟧</label></th>
    <td><span {sn_id}class="short_name {name_cls}">{sn_esc}</span>
{sn_input}      <span id="hints_short_name" class="edit_or_show_data data_description"><br/>⟦profile.profile.hints.short_name⟧People will see this name in discussions, messages and comments.⟦/⟧</span>
    </td>
  </tr>
  <tr>
    <th scope="row"><label for="user_sortable_name">⟦:profile.profile.labels.sortable_name⟧Sortable Name⟦/⟧</label></th>
    <td><span {sort_id}class="sortable_name {name_cls}">{sort_esc}</span>
{sort_input}      <span id="hints_sortable_name" class="edit_or_show_data data_description"><br/>⟦profile.profile.hints.sortable_name⟧This name appears in sorted lists.⟦/⟧</span>
    </td>
  </tr>
"#,
        name_id = if can_edit_name { "" } else { r#"id="name" "# },
        sn_id = if can_edit_name { "" } else { r#"id="short_name" "# },
        sort_id = if can_edit_name { "" } else { r#"id="sortable_name" "# },
        name_cls = if can_edit_name { "display_data" } else { "edit_or_show_data" },
        fn_esc = html_esc(full_name),
        sn_esc = html_esc(short_name),
        sort_esc = html_esc(sortable_name),
        name_input = if can_edit_name {
            format!(
                r#"      <input class="edit_data" maxlength="255" size="30" aria-describedby="hints_name" type="text" value="{}" name="user[name]" id="user_name" />
"#,
                html_esc(full_name)
            )
        } else {
            String::new()
        },
        sn_input = if can_edit_name {
            format!(
                r#"      <input class="edit_data" maxlength="255" size="30" aria-describedby="hints_short_name" type="text" value="{}" name="user[short_name]" id="user_short_name" />
"#,
                html_esc(short_name)
            )
        } else {
            String::new()
        },
        sort_input = if can_edit_name {
            format!(
                r#"      <input class="edit_data" maxlength="255" size="30" aria-describedby="hints_sortable_name" type="text" value="{}" name="user[sortable_name]" id="user_sortable_name" />
"#,
                html_esc(sortable_name)
            )
        } else {
            String::new()
        },
    );

    // Pronouns row
    let can_add_pronouns = shell.root_settings.truthy("can_add_pronouns");
    let can_change_pronouns = shell.root_settings.not_false("can_change_pronouns");
    // `@user.pronouns`: translated, nil unless the root allows pronouns
    let user_pronouns = user.pronouns.as_deref().filter(|_| can_add_pronouns).map(|p| crate::i18n::pronouns(l, p));
    if user_pronouns.is_some() || can_add_pronouns {
        let can_edit_this_pronoun = if can_manage_courses_admin {
            can_add_pronouns
        } else {
            can_change_pronouns
        };
        let none = crate::i18n::t_inferred(l, "None", &[]);
        let cur_p_disp = user_pronouns.as_deref().unwrap_or(&none);
        let _ = write!(
            out,
            r#"    <tr>
      <th scope="row"><label for="user_pronouns">⟦:profile.profile.labels.pronouns⟧Pronouns⟦/⟧</label></th>
      <td>
        <span id="pronouns" class="{}">{}</span>
"#,
            if can_edit_this_pronoun { "display_data" } else { "edit_or_show_data" },
            html_esc(cur_p_disp),
        );
        if can_edit_this_pronoun {
            out.push_str(
                r#"            <span class="edit_data">
              <select name="user[pronouns]" id="user_pronouns"><option value="">⟦⟧None⟦/⟧</option>"#,
            );
            let mut opts: Vec<String> = Vec::new();
            if can_add_pronouns {
                let root_yaml = parse_yaml_hash(shell.root.settings.as_deref());
                if let Some(Yaml::Array(arr)) = yget(&root_yaml, "pronouns") {
                    for item in arr {
                        if let Some(s) = item.as_str() {
                            let tr = crate::i18n::pronouns(l, s);
                            if !opts.contains(&tr) {
                                opts.push(tr);
                            }
                        }
                    }
                } else {
                    for def in ["she_her", "he_him", "they_them"] {
                        opts.push(crate::i18n::pronouns(l, def));
                    }
                }
            }
            if let Some(ref up) = user_pronouns {
                if !up.is_empty() && !opts.contains(up) {
                    opts.push(up.clone());
                }
            }
            for opt in opts {
                let sel = if user_pronouns.as_deref() == Some(opt.as_str()) {
                    r#" selected="selected""#
                } else {
                    ""
                };
                let esc = html_esc(&opt);
                let _ = write!(out, "\n<option{sel} value=\"{esc}\">{esc}</option>");
            }
            out.push_str("</select>\n            </span>\n");
        }
        out.push_str(
            r#"        <span class="edit_or_show_data data_description">
          <br/>
          ⟦⟧This pronoun will appear after your name when enabled⟦/⟧
        </span>
      </td>
    </tr>
"#,
        );
    }

    // Default Email row (only if > 1 active email channel)
    let active_emails: Vec<&db::ProfileChannelRow> = email_channels
        .iter()
        .copied()
        .filter(|c| c.workflow_state == "active")
        .collect();
    if active_emails.len() > 1 {
        let def_path = default_email.map(|c| c.path.as_str()).unwrap_or("");
        let _ = write!(
            out,
            r#"    <tr>
      <th scope="row"><label for="default_email_id">⟦:profile.profile.labels.default_email⟧Default Email⟦/⟧</label></th>
      <td>
        <span class="default_email unique_id display_data">{}</span>
        <select id="default_email_id" name="default_email_id" class="default_email edit_data">
"#,
            html_esc(def_path),
        );
        for cc in &active_emails {
            let sel = if default_email.is_some_and(|d| d.id == cc.id) {
                "selected"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                r#"            <option value="{}" {sel} >{}</option>"#,
                cc.id,
                html_esc(&cc.path),
            );
        }
        out.push_str("        </select>\n      </td>\n    </tr>\n");
    }

    // Language row: `available_locales` by `Canvas::ICU.collation_key` in
    // the page's locale; the system default is `infer_locale` from the
    // root account and the browser alone
    let names: Vec<(&str, &str)> = if l == "en" {
        LOCALES.to_vec()
    } else {
        let keys: Vec<String> = LOCALES.iter().map(|(_, n)| n.to_string()).collect();
        let order = canvas_db::page_locale::collate(pool, crate::api::locale::collation(l), &keys).await?;
        order.into_iter().map(|i| LOCALES[i]).collect()
    };
    let name_of = |code: &str| LOCALES.iter().find(|(c, _)| *c == code).map_or("", |(_, n)| *n);
    let system = match shell.root.default_locale.as_deref().filter(|d| crate::api::locale::available(d)) {
        Some(d) => d,
        None => req
            .accept_language
            .as_deref()
            .map(crate::page::locale::infer_browser_locale)
            .transpose()?
            .flatten()
            .unwrap_or("en"),
    };
    let no_language = html_esc(&crate::i18n::t_inferred(l, "System Default (%{language})", &[("language", name_of(system))]));
    let user_locale = shell.user.locale.as_deref();
    let shown = match user_locale {
        Some(code) => html_esc(name_of(code)),
        None => no_language.clone(),
    };
    let _ = write!(
        out,
        r#"  <tr>
    <th scope="row"><label for="user_locale">⟦:profile.profile.labels.locale⟧Language⟦/⟧</label></th>
    <td>
      <span class="locale display_data">{shown}</span>
      <span class="edit_data"><select class="locale" aria-describedby="hints_language" name="user[locale]" id="user_locale"><option value="">{no_language}</option>"#
    );
    for (code, label) in names {
        let sel = if user_locale == Some(code) { r#"selected="selected" "# } else { "" };
        let _ = write!(out, "\n<option {sel}value=\"{code}\">{}</option>", html_esc(label));
    }
    out.push_str(
        r#"</select>
      <i style="display: none;" class="locale-warning icon-warning" data-tooltip='{"tooltipClass":"popover", "position":"right"}'
   data-html-tooltip-title="<div class='popover-title'>⟦shared.locale_warning.crowdsourced_warning_title⟧Crowdsourced Language⟦/⟧</div><div class='popover-content'><p>
    ⟦shared.locale_warning.crowdsourced_warning_message⟧The language you have selected was translated via crowdsourcing.
    Instructure has not reviewed or verified the accuracy of the translation, and accepts no responsibility for your use of this language setting. Please use at your own discretion.⟦/⟧</p></div>">
</i>
      <span id="hints_language" class="data_description"><br/>⟦profile.profile.hints.language⟧This will override any browser or account settings.⟦/⟧</span>
      </span>
    </td>
  </tr>
"#,
    );

    // Time Zone row
    let root_tz = db::account_tz_and_settings(pool, root_id)
        .await?
        .and_then(|(tz, _)| tz);
    // `I18nTimeZone#to_s` and the display: `time_zones.<keyify>` in the locale
    let tz_name = |name: &str| crate::i18n::t(l, &format!("time_zones.{}", tz_keyify(name)), name, &[]);
    // `User#time_zone` reads back `rails_preferred_zone`; unset, the select
    // defaults to the root account's
    let user_tz = user.time_zone.as_deref().filter(|z| crate::time_parse::known_zone(z).is_some()).and_then(|z| crate::time_parse::account_zone_name(Some(z)));
    let tz_display = match user_tz.as_deref() {
        Some(name) => tz_name(name),
        None => crate::i18n::t(l, "profile.profile.none", "None", &[]),
    };
    let tz_selected = user_tz.or_else(|| crate::time_parse::account_zone_name(root_tz.as_deref())).unwrap_or_default();
    let tz_selected = tz_selected.as_str();
    let _ = write!(
        out,
        r#"  <tr>
    <th scope="row"><label for="user_time_zone">⟦:profile.profile.labels.time_zone⟧Time Zone⟦/⟧</label></th>
    <td>
      <span class="time_zone display_data">
          {}
      </span>
      <span class="edit_data"><select name="user[time_zone]" id="user_time_zone">"#,
        html_esc(&tz_display),
    );
    let mut tz_matched_first = false;
    for (i, &(val, label, is_sep)) in TIME_ZONES.iter().enumerate() {
        if is_sep {
            let _ = write!(out, r#"<option value="" disabled="disabled">{label}</option>"#);
        } else {
            if i > 0 {
                out.push('\n');
            }
            let sel = if !tz_matched_first && val == tz_selected {
                tz_matched_first = true;
                r#" selected="selected""#
            } else {
                ""
            };
            let label = match label.strip_prefix(val) {
                Some(offset) if l != "en" => format!("{}{offset}", tz_name(val)),
                _ => label.to_string(),
            };
            let _ = write!(out, r#"<option{sel} value="{}">{}</option>"#, html_esc(val), html_esc(&label));
        }
    }
    out.push_str("</select></span>\n    </td>\n  </tr>\n");

    // Subscribe to emails row (default account only)
    if is_default_account {
        let checked = if user.subscribe_to_emails.unwrap_or(false) {
            r#" checked="checked""#
        } else {
            ""
        };
        let _ = write!(
            out,
            r#"    <tr>
      <td colspan="2">
        <div class="edit_data">
          <label for="user_subscribe_to_emails" class="checkbox">
            <input name="user[subscribe_to_emails]" type="hidden" value="0" autocomplete="off" /><input type="checkbox" value="1"{checked} name="user[subscribe_to_emails]" id="user_subscribe_to_emails" />
            ⟦profile.profile.subscribe_to_emails⟧I want to receive information, news and tips from Instructure⟦/⟧
          </label>
        </div>
      </td>
    </tr>
"#
        );
    }

    // Password change rows
    if !password_pseudonyms.is_empty() {
        out.push_str(
            r#"  <tr class="edit_data_row select_change_password_row" style="display: none;">
    <th scope="row">⟦:profile.profile.labels.password⟧Password⟦/⟧</th>
    <td><label for="change_password_checkbox" class="checkbox"><input type="checkbox" id="change_password_checkbox" name="pseudonym[change_password]" value="1"/>⟦profile.profile.labels.change_password⟧Change Password⟦/⟧</label></td>
  </tr>
"#,
        );
        for (k, v) in &root_policy_entries {
            match k.as_str() {
                "minimum_character_length" => {
                    let vs = match v {
                        Value::String(s) => s.clone(),
                        Value::Number(n) => n.to_string(),
                        _ => String::new(),
                    };
                    let _ = write!(
                        out,
                        r#"        <tr class="change_password_row" style="display: none;">
          <td colspan="2">
            {}
          </td>
        </tr>
"#,
                        html_esc(&crate::i18n::t_inferred(l, "Must be at least %{value} Characters in length", &[("value", &vs)])),
                    );
                }
                "require_number_characters" => {
                    out.push_str(
                        r#"        <tr class="change_password_row" style="display: none;">
          <td colspan="2">
            ⟦⟧Must contain a number character (ie: 0...9).⟦/⟧
          </td>
        </tr>
"#,
                    );
                }
                "require_symbol_characters" => {
                    out.push_str(
                        r#"        <tr class="change_password_row" style="display: none;">
          <td colspan="2">
            ⟦⟧Must contain a symbol character (ie: ! @ # $ %).⟦/⟧
          </td>
        </tr>
"#,
                    );
                }
                _ => {}
            }
        }
        out.push_str(
            r#"    <tr class="change_password_row" style="display: none;">
      <td colspan="2">
        ⟦⟧Must not use words or sequences of characters common in passwords (ie: password, 12345, etc...)⟦/⟧
      </td>
    </tr>
"#,
        );
    }

    out.push_str(
        r#"  <tr class="change_password_row" style="display: none;">
    <th class="nobr" scope="row"><label for="profile_pseudonym_id">⟦:profile.profile.labels.password_for⟧Password For⟦/⟧</label></th>
    <td>
      <select name="pseudonym[password_id]" id="profile_pseudonym_id">
"#,
    );
    for p in &password_pseudonyms {
        let _ = writeln!(
            out,
            r#"          <option value="{}">{}</option>"#,
            p.id,
            html_esc(&p.unique_id),
        );
    }
    out.push_str(
        r##"      </select>
    </td>
  </tr>
  <tr class="change_password_row" style="display: none;">
    <th scope="row"><label for="old_password">⟦:profile.profile.labels.old_password⟧Old Password⟦/⟧</label></th>
    <td><input type="password" style="width: 150px;" id="old_password" name="pseudonym[old_password]"/></td>
  </tr>
  <tr class="change_password_row" style="display: none;">
    <th scope="row"><label for="pseudonym_password">⟦:profile.profile.labels.new_password⟧New Password⟦/⟧</label></th>
    <td><input value="" style="width: 150px;" type="password" name="pseudonym[password]" id="pseudonym_password" /></td>
  </tr>
  <tr class="change_password_row" style="display: none;">
    <th scope="row"><label for="pseudonym_password_confirmation">⟦:profile.profile.labels.confirm_password⟧Confirm Password⟦/⟧</label></th>
    <td><input value="" style="width: 150px;" type="password" name="pseudonym[password_confirmation]" id="pseudonym_password_confirmation" /></td>
  </tr>
  <tr class="edit_data_row more_options_link_row" style="display: none;">
    <th scope="row" colspan="2"><a href="#" class="more_options_link" style="display: none;">⟦profile.profile.links.more_options⟧more options⟦/⟧</a></th>
  </tr>

  <tr class="edit_data_row" style="display: none;">
    <td colspan="2">
      <div class="form-actions">
        <button type="button" class="btn cancel_button">⟦buttons.cancel⟧Cancel⟦/⟧</button>
        <button type="submit" class="btn btn-primary">⟦profile.profile.buttons.update_settings⟧Update Settings⟦/⟧</button>
      </div>
    </td>
  </tr>
</table>
</form>"##,
    );

    let deferred_js_bundles = vec!["profile"];
    let mut js_bundles = vec!["locale"];
    let css_bundles = if is_registered {
        vec!["ways_to_contact", "profile_edit", "pairing_code", "locale"]
    } else {
        vec!["profile_edit", "pairing_code", "locale"]
    };

    let login_host = if !shell.default_host.contains(':') {
        if let Some((_, port)) = req.host.rsplit_once(':') {
            format!("{}:{port}", shell.default_host)
        } else {
            shell.default_host.clone()
        }
    } else {
        shell.default_host.clone()
    };

    if is_registered {
        // Ways to Log In
        let login_hide = if pseudonyms.len() > 1 { "" } else { "display: none; " };
        let _ = write!(
            out,
            r#"<div style="{login_hide}margin-bottom: 20px;">
<h2>⟦profile.profile.headers.ways_to_log_in⟧Ways to Log In⟦/⟧</h2>
<table class="summary pseudonym_list">
  <thead>
    <tr>
      <th scope="col">⟦profile.profile.headers.organization⟧Organization⟦/⟧</th>
      <th scope="col">⟦profile.profile.headers.login⟧Login⟦/⟧</th>
    </tr>
  </thead>
"#
        );
        for (p, &can_del_p) in pseudonyms.iter().zip(pseudonym_can_delete.iter()) {
            let del_style = if can_del_p { "" } else { "display: none;" };
            let _ = write!(
                out,
                r#"  <tr id="pseudonym_{}" class="pseudonym">
    <td>{}</td>
    <td>
      <div style="display: flex; flex-direction: row; justify-content: space-between;">
        <a style="margin-right: 6px" href="http://{}/login" class="not_external">{}</a>
        <a class="delete_pseudonym_link no-hover" href="{}/profile/pseudonyms/{}" style="{del_style}" title="⟦profile.profile.titles.remove_account_from_profile⟧Remove account from this profile⟦/⟧"><img alt="⟦⟧Remove account from this profile⟦/⟧" src="{delete_img}" /></a>
      </div>
    </td>
  </tr>
"#,
                p.id,
                html_esc(p.account_name.as_deref().unwrap_or("")),
                html_esc(&login_host),
                html_esc(&p.unique_id),
                html_esc(&origin),
                p.id,
            );
        }
        out.push_str(
            r##"</table>
<div style="text-align: center; display: none;">
  <a href="#" class="add">⟦profile.profile.links.add_account⟧Add Account⟦/⟧</a>
</div>
</div>
"##,
        );

        if inbox_opt_out_ff {
            let dis_checked = if shell.prefs.truthy("disabled_inbox") {
                "checked"
            } else {
                ""
            };
            let _ = write!(
                out,
                r#"<h2>⟦profile.profile.headers.inbox_opt_out⟧Conversations Inbox Opt-out⟦/⟧</h2>
<p>
  <label for="disable_inbox"><input type="checkbox" id="disable_inbox" {dis_checked}/>
  ⟦profile.profile.labels.disable_inbox⟧Disable the Conversation&#39;s Inbox unread messages badge and send all conversation messages and notifications via email, ASAP.⟦/⟧</label>
</p>
"#
            );
        }

        let dir_left = crate::i18n::direction(l, "left");
        let dir_right = crate::i18n::direction(l, "right");
        if !service_enabled(shell.root.allowed_services.as_deref(), "none") {
            let show_svc_checked = if user.show_user_services.unwrap_or(false) {
                "checked"
            } else {
                ""
            };
            let gd_on = google_drive_ff && service_enabled(shell.root.allowed_services.as_deref(), "google_drive");
            let diigo_on = diigo_ff && service_enabled(shell.root.allowed_services.as_deref(), "diigo");
            let _ = write!(
                out,
                r##"<a name="registered_web_services"></a>
<h2>⟦profile.profile.headers.web_services⟧Web Services⟦/⟧</h2>
<p>⟦profile.profile.web_services⟧Canvas can make your life a lot easier by tying itself in with the web tools
you already use.  Click any of the services in &quot;Other Services&quot; to see what we mean.⟦/⟧</p>
<p>
<input type="checkbox" id="show_user_services" {show_svc_checked}/> <label for="show_user_services">⟦profile.profile.labels.show_user_services⟧Let fellow course/group members see which services I&#39;ve linked to my profile⟦/⟧</label>
</p>
<table role="presentation" style="width: 100%;"><tr>
  <td class="services-cell">
    <div>
      <h3>⟦profile.profile.headers.registered_services⟧Registered Services⟦/⟧</h3>
      <div style="margin-{dir_left}: 20px; margin-bottom: 20px;">
      <ul id="registered_services" class="unstyled_list">
        <li id="service_blank" class="service clearfix" style="display: none;">
          <a href="{origin}/profile/user_services/%7B%7B%20id%20%7D%7D" class="delete_service_link no-hover" style="float: {dir_right};" title="⟦profile.profile.titles.unregister_service⟧Unregister Service⟦/⟧"><img alt="⟦⟧Unregister Service⟦/⟧" src="{delete_circle_img}" /></a>
          <span class="service">&nbsp;</span>
        </li>
      </ul>
      ⟦profile.profile.no_registered_services⟧No Registered Services⟦/⟧
      </div>
    </div>
  </td>
  <td class="services-cell">
    <h3>⟦profile.profile.headers.other_services⟧Other Services⟦/⟧</h3>
    <div style="margin-{dir_left}: 20px;">
    ⟦:profile.profile.labels.other_services⟧Click any service below to register⟦/⟧
    <ul id="unregistered_services" class="unstyled_list">
      <li id="unregistered_service_google_drive" class="service" style="{gd_hide}">
        <a href="#" class="btn btn-small"><img alt="" src="{gdrive_img}" /> ⟦profile.profile.links.google_drive⟧Google Drive⟦/⟧</a>
      </li>
      <li id="unregistered_service_diigo" class="service" style="{diigo_hide}">
        <a href="#" class="btn btn-small"><img alt="" src="{diigo_img}" /> ⟦profile.profile.links.diigo⟧Diigo⟦/⟧</a>
      </li>
    </ul>
    <div id="register_service_mount_point"></div>
    </div>
  </td>
</tr></table>
"##,
                origin = html_esc(&origin),
                gd_hide = if gd_on { "" } else { "display: none;" },
                diigo_hide = if diigo_on { "" } else { "display: none;" },
            );
        }

        // Approved Integrations
        let disable_attr = if allow_token_creation { "" } else { "disabled" };
        let no_approved = if tokens.is_empty() {
            "    <div id=\"no_approved_integrations\">⟦profile.profile.no_approved_integrations⟧Third-party applications can request permission to access\nthe Canvas site on your behalf.  As you begin authorizing\napplications you will see them listed here.⟦/⟧</div>\n"
        } else {
            ""
        };
        let holder_style = if tokens.is_empty() { "display: none;" } else { "" };
        let _ = write!(
            out,
            r##"<h2>⟦:profile.profile.labels.headers.approved_integrations⟧Approved Integrations⟦/⟧</h2>
<div style="margin-{dir_left}: 20px;">
{no_approved}  <div id="access_tokens_holder" style="{holder_style}">
    ⟦profile.profile.approved_integrations⟧These are the third-party applications you have authorized
to access the Canvas site on your behalf:⟦/⟧

    <table id="access_tokens" class="summary" style="margin-top: 10px;">
      <thead>
        <tr>
          <th scope="col">⟦profile.profile.headers.application_abbrev⟧App⟦/⟧</th>
          <th scope="col">⟦profile.profile.headers.state⟧Status⟦/⟧</th>
          <th scope="col">⟦profile.profile.headers.purpose⟧Purpose⟦/⟧</th>
          <th scope="col">⟦profile.profile.headers.dates⟧Dates⟦/⟧</th>
          <th scope="col">⟦profile.profile.headers.action⟧Details⟦/⟧</th>
          <th scope="col">⟦profile.profile.headers.remove⟧Remove⟦/⟧</th>
        </tr>
      </thead>
      <tbody>
        {token_rows}<tr class="access_token blank" style="display: none;">
  <td class="app_name">⟦profile.access_token.default_app_name⟧No App⟦/⟧</td>
  <td class="workflow_state">
    
  </td>
  <td class="purpose">&nbsp;</td>
  <td class="dates">
    <table class="subtable" role="presentation">
      <tr>
        <td>⟦:profile.access_token.labels.token_expires⟧Expires⟦/⟧</td>
        <td class="expires nobr">⟦profile.access_token.profile.token_never_expires⟧never⟦/⟧</td>
      </tr><tr>
        <td class="nobr">⟦:profile.access_token.labels.token_last_used⟧Last Used⟦/⟧</td>
        <td class="used nobr">--</td>
      </tr>
    </table>
  </td>
  <td>
    <a href="#" aria-label="{blank_details}" rel="{origin}/api/v1/users/self/tokens/%7B%7B%20id%20%7D%7D" class="show_token_link">⟦profile.access_token.links.token_details⟧details⟦/⟧</a>
  </td>
  <td class="links">
      <a href="#" aria-label="{blank_delete}" class="delete_key_link" rel="{origin}/api/v1/users/self/tokens/%7B%7B%20id%20%7D%7D" title="⟦profile.access_token.titles.delete_this_token⟧Delete this Token⟦/⟧"><i class="icon-trash" role="presentation"></i></a>
  </td>
</tr>
      </tbody>
    </table>
  </div>
  <div style="margin-top: 10px;">
    <a href="#" class="btn btn-primary add_access_token_link" {disable_attr} >
      <i class="icon-plus" aria-hidden="true"></i> ⟦profile.profile.buttons.new_access_token⟧New Access Token⟦/⟧
    </a>
"##,
            origin = html_esc(&origin),
            blank_details = html_esc(&crate::i18n::t_inferred(l, "%{appName} Details", &[("appName", "")])),
            blank_delete = html_esc(&crate::i18n::t_inferred(l, "Delete %{appName} Token", &[("appName", "")])),
        );
        if !allow_token_creation {
            out.push_str(
                r#"      <a class="icon-info"
          tabindex="0"
          data-tooltip='{"tooltipClass":"popover popover-padded", "position":"right"}'
          title="⟦⟧Your Canvas administrators have chosen to limit your ability to generate your own access token. Please reach out to your Canvas administrators to have them generate an access token on your behalf.⟦/⟧">
          <span class="screenreader-only">⟦⟧Why can&#39;t I create an access token?⟦/⟧</span>
      </a>
"#,
            );
        }
        let _ = write!(
            out,
            r##"  </div>
  <div id='access_token_details_mount_point'></div>
  <div id='new_access_token_mount_point'></div>
</div>

<h2 aria-hidden=true>⟦⟧Feature Options⟦/⟧</h2>
<div class="feature-flag-wrapper">
  <!-- this is populated by FeatureFlagAdminView -->
</div>

<div id="profile_pic_dialog" style="display: none;">
  <a href="{origin}/profile/profile_pictures" class="profile_pics_url" style="display: none;">&nbsp;</a>
  ⟦profile.profile.profile_pictures⟧Select the image you&#39;d like to use as your profile pic, or upload a new image:⟦/⟧
  <div class="profile_pic_list" style="background: #eee; padding: 5px; -moz-border-radius: 5px; margin: 5px 10px;">
    <h3 style="padding-{dir_left}: 10px; padding-top: 10px;">⟦profile.profile.headers.loading_images⟧Loading Images...⟦/⟧</h3>
    <div class="clear"></div>
  </div>
  <a href="#" class="add_pic_link add">⟦profile.profile.links.upload_new_image⟧Upload a new Image⟦/⟧</a>
  <form id="add_pic_form" style="display: none;" enctype="multipart/form-data" action="/users/{me}/files.json" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{csrf_input}
    <input type="hidden" name="format" value="text" />
    <input type="file" name="attachment[uploaded_data]" id="attachment_uploaded_data" />
    <button type="submit" class="btn btn-small">⟦profile.profile.buttons.add_picture_file⟧Add File⟦/⟧</button>
</form>  <div class="form-actions">
    <button type="button" class="btn cancel_button button-secondary">⟦buttons.cancel⟧Cancel⟦/⟧</button>
    <button type="button" class="btn select_button btn-primary">⟦profile.profile.buttons.select_image⟧Select Image⟦/⟧</button>
  </div>
</div>
"##,
            origin = html_esc(&origin),
        );
    } else {
        // Unregistered user alert
        js_bundles.push("confirm_email");
        let email_str = default_email.map(|c| c.path.as_str()).unwrap_or("");
        let cc_id = default_email.map(|c| c.id).ok_or(Fallback("profile#settings unreg without cc"))?;
        let wrapped = crate::i18n::t_wrapped(
            l,
            "",
            "Before you can edit your profile, you need to verify your email address (%{email}) by clicking the link in the email we sent you.\nIf you don't see it, *click to re-send the email*, and make sure to check your spam box.\n",
            &[("email", "\u{1}")],
            &[&format!(r#"<a href="/confirmations/{me}/re_send/{cc_id}" class="re_send_confirmation_link">\1</a>"#)],
        );
        let _ = write!(
            out,
            "  <p class=\"alert alert-info\">\n    {}\n  </p>\n",
            wrapped.replace('\u{1}', &html_esc(email_str)),
        );
    }

    let out = crate::i18n::resolve(&out, l).ok_or(Fallback("profile#settings marked text"))?;
    let right_side = match right_side {
        Some(rs) => Some(crate::i18n::resolve(&rs, l).ok_or(Fallback("profile#settings marked text"))?),
        None => None,
    };
    let page = Page {
        // `known_user` is a `MessageableUser` record: `js_env` stringifies ids
        // only in hashes, so its `as_json` keeps the integer id
        raw_env_keys: vec!["PROFILE.known_user"],
        title: Some(format!("\n  {}\n", crate::i18n::t_inferred(l, "User Settings", &[]))),
        deferred_js_bundles,
        js_bundles,
        css_bundles,
        env,
        crumbs: vec![
            Crumb::link(short_name.to_string(), "/profile"),
            Crumb::text(crate::i18n::t_inferred(l, "Settings", &[])),
        ],
        tabs: Some(nav::profile_tabs(&shell)),
        active_tab: Some("profile_settings".into()),
        context_asset: Some(format!("user_{me}")),
        context_in_env: true,
        instui_topnav: true,
        content: out,
        right_side,
        ..Page::default()
    };
    let resp = page::render(&req, &shell, page).await?;
    if let Some(dumped) = dismissed_prefs {
        db::update_user_preferences(req.ctx.app.db.default_pool(), shell.user.id, &dumped, now).await?;
    }
    Ok(resp)
}

fn fmt_dt(t: Option<chrono::NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |dt| {
        Value::String(dt.format("%Y-%m-%dT%H:%M:%SZ").to_string())
    })
}

pub(crate) async fn known_user_json(
    pool: &canvas_db::PgPool,
    user_id: i64,
    can_add_pronouns: bool,
    locale: &str,
) -> Result<Value, Fallback> {
    let row = db::find_known_user_row(pool, user_id).await?;
    let pronouns = row
        .pronouns
        .as_deref()
        .filter(|_| can_add_pronouns)
        .map(|p| crate::i18n::pronouns(locale, p));
    let prefs_val = match row.preferences.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => match yaml::decode(s) {
            Ok(v) => crate::api::raised::yaml_as_json(&v)?,
            Err(_) => json!({}),
        },
        None => json!({}),
    };
    let stuck: Vec<String> = row
        .stuck_sis_fields
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    Ok(json!({
        "user": {
            "id": row.id,
            "name": row.name,
            // `User#sortable_name` / `#short_name` fall back on the name
            "sortable_name": row.sortable_name.clone().or_else(|| {
                let (given, surname, suffix) = canvas_serializers::user::name_parts(row.name.as_deref(), false);
                let given = [given, suffix].into_iter().flatten().collect::<Vec<_>>().join(" ");
                Some(match surname {
                    Some(s) => format!("{s}, {given}").trim().to_string(),
                    None => given,
                })
            }),
            "workflow_state": row.workflow_state,
            // `time_zone_attribute` serializes the zone as its tzinfo name
            "time_zone": match row.time_zone.as_deref() {
                Some(tz) => Some(crate::time_parse::tzinfo_name(tz)?),
                None => None,
            },
            "created_at": fmt_dt(Some(row.created_at)),
            "updated_at": fmt_dt(Some(row.updated_at)),
            "avatar_image_url": row.avatar_image_url,
            "avatar_image_source": row.avatar_image_source,
            "avatar_image_updated_at": fmt_dt(row.avatar_image_updated_at),
            "school_name": row.school_name,
            "school_position": row.school_position,
            "short_name": row.short_name.clone().or_else(|| row.name.clone()),
            "deleted_at": fmt_dt(row.deleted_at),
            "show_user_services": row.show_user_services,
            "reminder_time_for_due_dates": row.reminder_time_for_due_dates,
            "reminder_time_for_grading": row.reminder_time_for_grading,
            "storage_quota": row.storage_quota,
            "visible_inbox_types": row.visible_inbox_types,
            "subscribe_to_emails": row.subscribe_to_emails,
            "preferences": prefs_val,
            "avatar_state": row.avatar_state.as_deref().unwrap_or("none"),
            "locale": row.locale,
            "browser_locale": row.browser_locale,
            "unread_conversations_count": row.unread_conversations_count,
            "stuck_sis_fields": stuck,
            "public": row.public,
            "initial_enrollment_type": row.initial_enrollment_type,
            "crocodoc_id": row.crocodoc_id,
            "last_logged_out": fmt_dt(row.last_logged_out),
            "lti_context_id": row.lti_context_id,
            "turnitin_id": row.turnitin_id,
            "lti_id": row.lti_id,
            "pronouns": pronouns,
            "root_account_ids": row.root_account_ids,
            "merged_into_user_id": row.merged_into_user_id,
            "instructure_identity_id": row.instructure_identity_id,
        }
    }))
}

/// `User#details_editable_by_user` plus `can_edit_avatar`.
pub(crate) struct DetailsEditable {
    pub(crate) name: bool,
    pub(crate) profile: bool,
    pub(crate) bio: bool,
    pub(crate) title: bool,
    pub(crate) links: bool,
    pub(crate) channels: bool,
    pub(crate) avatar: bool,
}

pub(crate) fn details_editable(pseudonyms: &[db::ProfilePseudonymRow], avatar_state: Option<&str>) -> DetailsEditable {
    let acct_settings_list: Vec<Settings> = pseudonyms
        .iter()
        .map(|p| Settings::parse(p.account_settings.as_deref()))
        .collect();
    let check_perm = |f: &dyn Fn(&Settings) -> bool| -> bool {
        if acct_settings_list.is_empty() {
            true
        } else {
            acct_settings_list.iter().any(f)
        }
    };
    let can_edit_name = check_perm(&|s| s.not_false("users_can_edit_name"));
    let can_edit_profile = check_perm(&|s| s.not_false("users_can_edit_profile"));
    let can_edit_bio = check_perm(&|s| s.not_false("users_can_edit_bio") && s.not_false("users_can_edit_profile"));
    let can_edit_title = check_perm(&|s| s.not_false("users_can_edit_title") && s.not_false("users_can_edit_profile"));
    let can_edit_profile_links =
        check_perm(&|s| s.not_false("users_can_edit_profile_links") && s.not_false("users_can_edit_profile"));
    let can_edit_channels = check_perm(&|s| s.not_false("users_can_edit_comm_channels"));
    let can_edit_avatar = can_edit_profile && avatar_state != Some("locked");

    DetailsEditable {
        name: can_edit_name,
        profile: can_edit_profile,
        bio: can_edit_bio,
        title: can_edit_title,
        links: can_edit_profile_links,
        channels: can_edit_channels,
        avatar: can_edit_avatar,
    }
}

/// Inputs `profile_core_json` reads (the settings and show pages load them).
pub(crate) struct ProfileCore<'a> {
    pub(crate) req: &'a Req,
    pub(crate) pflags: &'a mut PolicyFlags<'a>,
    pub(crate) fenv: &'a FlagEnv<'a>,
    pub(crate) facts: &'a canvas_policy::facts::Facts,
    pub(crate) rows: &'a Rows,
    pub(crate) me: i64,
    pub(crate) root_id: i64,
    pub(crate) now: chrono::NaiveDateTime,
    pub(crate) can_read_sis: bool,
    pub(crate) can_read_email: bool,
    pub(crate) time_zone: Option<&'a str>,
    pub(crate) uuid: Option<&'a str>,
    pub(crate) lti_context_id: Option<&'a str>,
    pub(crate) locale: &'a str,
    pub(crate) user_locale: Option<&'a str>,
    pub(crate) can_add_pronouns: bool,
    pub(crate) pronouns: Option<&'a str>,
}

/// `user_profile_json(profile, viewer, session, [])` for the viewer's own
/// profile, through `use_classic_font_in_k5`.
pub(crate) async fn profile_core_json(c: ProfileCore<'_>) -> Result<Map<String, Value>, Fallback> {
    let ProfileCore {
        req, pflags, fenv, facts, rows, me, root_id, now, can_read_sis, can_read_email,
        time_zone, uuid, lti_context_id, locale, user_locale, can_add_pronouns, pronouns,
    } = c;
    let pool = req.ctx.app.db.default_pool();
    let origin = req.base_url();
    let (mut profile_json, pseudo_unique_id, pseudo_sis_id, pseudo_integration_id) = pflags
        .settle(fenv, |flags| {
            let p = Policy::new(facts, flags, now);
            let view = View {
                p: &p,
                rows,
                viewer: Some(me),
                domain_root: root_id,
                origin: &origin,
            };
            let mut full = view.user_json_in_account(me, root_id, &[], &[])?;
            let u = view.user(me);
            let user_account = view
                .rows
                .pseudonyms
                .get(&u.id)
                .and_then(|l| l.iter().find(|ps| ps.workflow_state != "deleted"))
                .map_or(view.p.facts.default_account.0, |ps| ps.account_id);
            let user_avatars_on = service_enabled(
                view.rows
                    .accounts
                    .get(&user_account)
                    .and_then(|a| a.row.allowed_services.as_deref()),
                "avatars",
            );
            if user_avatars_on {
                if u.avatar_image_url.is_some()
                    && matches!(
                        u.avatar_image_source.as_deref(),
                        Some("attachment" | "external" | "gravatar")
                    )
                {
                    return Err(Unported("profile#settings custom avatar url"));
                }
                let fallback_av = format!("{}/images/messages/avatar-50.png", view.origin);
                let av = u
                    .avatar_image_url
                    .clone()
                    .filter(|s| !s.is_empty())
                    .map(|url| {
                        if url.starts_with("http://") || url.starts_with("https://") {
                            url
                        } else {
                            format!("{}{url}", view.origin)
                        }
                    })
                    .unwrap_or(fallback_av);
                full.insert("avatar_url".into(), Value::String(av));
            }
            let mut sliced = Map::new();
            for k in [
                "id",
                "name",
                "short_name",
                "sortable_name",
                "sis_user_id",
                "sis_login_id",
                // `user_json` adds `login_id` only where the context grants
                // `view_user_logins`; a profile never does, so it comes last
                // from the `||=` below
                "avatar_url",
                "integration_id",
                "pronouns",
            ] {
                if let Some(v) = full.get(k) {
                    // Defense-in-depth: never emit sis_user_id without read_sis
                    if k == "sis_user_id" && !can_read_sis {
                        continue;
                    }
                    sliced.insert(k.to_string(), v.clone());
                }
            }
            let active_ps = rows
                .pseudonyms
                .get(&me)
                .and_then(|list| list.iter().find(|ps| ps.workflow_state != "deleted"));
            Ok::<_, Unported>((
                sliced,
                active_ps.map(|ps| ps.unique_id.clone()),
                active_ps.and_then(|ps| ps.sis_user_id.clone()),
                active_ps.and_then(|ps| ps.integration_id.clone()),
            ))
        })
        .await.map_err(Fallback::from)?
        .map_err(|u| Fallback(u.0))?;

    if profile_json.contains_key("pronouns") {
        let translated = pronouns
            .filter(|_| can_add_pronouns)
            .map(|p| crate::i18n::pronouns(locale, p));
        profile_json.insert("pronouns".into(), json!(translated));
    }
    let profile_row = db::find_user_profile(pool, me).await?;
    profile_json.insert(
        "title".into(),
        profile_row
            .as_ref()
            .and_then(|p| p.title.clone())
            .map_or(Value::Null, Value::String),
    );
    profile_json.insert(
        "bio".into(),
        profile_row
            .as_ref()
            .and_then(|p| p.bio.clone())
            .map_or(Value::Null, Value::String),
    );
    profile_json.insert(
        "pronunciation".into(),
        profile_row
            .as_ref()
            .and_then(|p| p.pronunciation.clone())
            .map_or(Value::Null, Value::String),
    );
    if can_read_email {
        profile_json.insert(
            "primary_email".into(),
            rows.emails
                .get(&me)
                .cloned()
                .map_or(Value::Null, Value::String),
        );
    }
    if !profile_json.contains_key("login_id") || profile_json["login_id"].is_null() {
        profile_json.insert(
            "login_id".into(),
            pseudo_unique_id.map_or(Value::Null, Value::String),
        );
    }
    if can_read_sis && (!profile_json.contains_key("sis_user_id") || profile_json["sis_user_id"].is_null()) {
        profile_json.insert(
            "sis_user_id".into(),
            pseudo_sis_id.map_or(Value::Null, Value::String),
        );
    }
    if !profile_json.contains_key("integration_id") || profile_json["integration_id"].is_null() {
        profile_json.insert(
            "integration_id".into(),
            pseudo_integration_id.map_or(Value::Null, Value::String),
        );
    }
    let root_tz = db::account_tz_and_settings(pool, root_id)
        .await?
        .and_then(|(tz, _)| tz);
    let raw_tz = time_zone
        .or(root_tz.as_deref())
        .unwrap_or("UTC");
    profile_json.insert("time_zone".into(), Value::String(crate::time_parse::tzinfo_name(raw_tz)?));
    profile_json.insert("locale".into(), user_locale.map_or(Value::Null, |s| Value::String(s.to_string())));
    profile_json.insert("effective_locale".into(), Value::String(locale.to_string()));
    let feed_code = format!("user_{}", uuid.unwrap_or(""));
    profile_json.insert(
        "calendar".into(),
        json!({ "ics": format!("{origin}/feeds/calendars/{feed_code}.ics") }),
    );
    if let Some(lti) = lti_context_id.filter(|s| !s.is_empty()) {
        profile_json.insert("lti_user_id".into(), Value::String(lti.to_string()));
    }
    profile_json.insert("k5_user".into(), Value::Bool(false));
    profile_json.insert("use_classic_font_in_k5".into(), Value::Bool(false));
    Ok(profile_json)
}

fn form_urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

/// One `profile/_access_token` row.
fn access_token_row(
    t: &canvas_db::users_profile_form::SettingsToken,
    origin: &str,
    zone: &crate::routes::calendar::tz::CalTz,
    now: chrono::NaiveDateTime,
    locale: &str,
    can_delete: bool,
    is_masquerading: bool,
) -> String {
    let app_raw = t.app_name.as_deref().unwrap_or("No App");
    let app = html_esc(app_raw);
    let expired = t.permanent_expires_at.is_some_and(|e| e < now);
    let local_now = zone.utc_to_local(now);
    let state_en = if expired {
        "expired"
    } else {
        match t.workflow_state.as_str() {
            "pending" => "pending",
            "active" => "active",
            other => other,
        }
    };
    let state = match state_en {
        "expired" | "pending" | "active" => crate::i18n::t_inferred(locale, state_en, &[]),
        other => other.to_string(),
    };
    let hint = html_esc(t.token_hint.as_deref().unwrap_or(""));
    let mut row = format!(
        "<tr class=\"access_token \" style=\"\">\n  <td class=\"app_name\">{app}</td>\n  <td class=\"workflow_state\">\n    {}\n",
        html_esc(&state)
    );
    if t.workflow_state == "pending" && !is_masquerading {
        let act = html_esc(&crate::i18n::t_inferred(locale, "activate", &[]));
        let _ = write!(
            row,
            "    (<a href=\"#\" class=\"activate_token_link\" rel=\"{origin}/profile/tokens/{}/activate\">{act}</a>)\n",
            t.id
        );
    }
    let purpose = t.purpose.as_deref().map_or("&nbsp;".to_string(), html_esc);
    let expires = t.permanent_expires_at.map_or_else(
        || crate::i18n::t(locale, "profile.access_token.profile.token_never_expires", "never", &[]),
        |d| crate::i18n::datetime_string_event(locale, zone.utc_to_local(d), local_now),
    );
    let used = t.last_used_at.map_or_else(
        || "--".to_string(),
        |d| crate::i18n::datetime_string_event(locale, zone.utc_to_local(d), local_now),
    );
    let expires_label = html_esc(&crate::i18n::before_label(
        locale,
        &crate::i18n::t(locale, "profile.access_token.labels.token_expires", "Expires", &[]),
    ));
    let last_used_label = html_esc(&crate::i18n::before_label(
        locale,
        &crate::i18n::t(locale, "profile.access_token.labels.token_last_used", "Last Used", &[]),
    ));
    let details_aria = html_esc(&crate::i18n::t_inferred(locale, "%{appName} Details", &[("appName", app_raw)]));
    let details_link = html_esc(&crate::i18n::t(locale, "profile.access_token.links.token_details", "details", &[]));
    let delete_link = if can_delete {
        let delete_aria = html_esc(&crate::i18n::t_inferred(locale, "Delete %{appName} Token", &[("appName", app_raw)]));
        let delete_title = html_esc(&crate::i18n::t(
            locale,
            "profile.access_token.titles.delete_this_token",
            "Delete this Token",
            &[],
        ));
        format!(
            "      <a href=\"#\" aria-label=\"{delete_aria}\" class=\"delete_key_link\" rel=\"{origin}/api/v1/users/self/tokens/{hint}\" title=\"{delete_title}\"><i class=\"icon-trash\" role=\"presentation\"></i></a>\n"
        )
    } else {
        String::new()
    };
    row.push_str(&format!(
        "  </td>\n  <td class=\"purpose\">{purpose}</td>\n  <td class=\"dates\">\n    <table class=\"subtable\" role=\"presentation\">\n      <tr>\n        <td>{expires_label}</td>\n        <td class=\"expires nobr\">{}</td>\n      </tr><tr>\n        <td class=\"nobr\">{last_used_label}</td>\n        <td class=\"used nobr\">{}</td>\n      </tr>\n    </table>\n  </td>\n  <td>\n    <a href=\"#\" aria-label=\"{details_aria}\" rel=\"{origin}/api/v1/users/self/tokens/{id}\" class=\"show_token_link\">{details_link}</a>\n  </td>\n  <td class=\"links\">\n{delete_link}  </td>\n</tr>\n        ",
        html_esc(&expires),
        html_esc(&used),
        id = t.id,
    ));
    row
}
