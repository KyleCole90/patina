//! `GET /courses/:course_id/users/:id` (`context#roster_user`, Course branch)
//! rendering `context/roster_user.html.erb` (classic) and
//! `context/new_roster_user.html.erb` (profiles) with `users/_name` and
//! `users/_logins`.

use axum::response::Response;
use canvas_db::courses_rows::{self as cdb, RosterUserEnrollment};
use canvas_db::feature_flags::ContextRef;
use canvas_db::users_rows as sdb;
use canvas_flags::Env as FlagEnv;
use canvas_policy::Policy;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::page::nav::Crumb;
use crate::page::{self, CourseShell, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;
use crate::routes::calendar::tz::CalTz;

pub(super) const RIGHTS: &[&str] = &[
    "read_roster",
    "read_as_admin",
    "send_messages",
    "read_reports",
    "view_all_grades",
    "manage_grades",
    "manage_students",
    "allow_course_admin_actions",
    "manage_account_settings",
    "manage_sis",
    "read_email_addresses",
    "use_student_view",
    "manage",
];

fn esc(s: &str) -> String {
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

/// `Enrollment.readable_type`.
fn readable_type(kind: &str) -> &'static str {
    match kind {
        "TeacherEnrollment" => "Teacher",
        "TaEnrollment" => "TA",
        "DesignerEnrollment" => "Designer",
        "StudentEnrollment" | "StudentViewEnrollment" => "Student",
        "ObserverEnrollment" => "Observer",
        _ => "",
    }
}

/// `User#pronouns` (translated defaults when `can_add_pronouns` is on).
pub(crate) fn translate_pronouns(locale: &str, raw: Option<&str>, allowed: bool) -> Option<String> {
    if !allowed {
        return None;
    }
    let p = raw.filter(|s| !s.is_empty())?;
    Some(match p {
        "she_her" => crate::i18n::t_inferred(locale, "She/Her", &[]),
        "he_him" => crate::i18n::t_inferred(locale, "He/Him", &[]),
        "they_them" => crate::i18n::t_inferred(locale, "They/Them", &[]),
        other => other.to_string(),
    })
}

/// User and account rights `roster_user` reads, from one policy pass.
struct UserRights {
    read: bool,
    read_profile: bool,
    read_reports: bool,
    remove_avatar: bool,
    view_statistics: bool,
    manage: bool,
    manage_user_details: bool,
    rename: bool,
    merge: bool,
    generate_observer_pairing_code: bool,
    view_user_generated_access_tokens: bool,
    root_manage_user_logins: bool,
    root_manage_sis: bool,
    root_read_sis: bool,
    root_become_user: bool,
    root_manage_site_settings: bool,
    site_admin_logins: bool,
    root_subset: bool,
    reset_mfa: bool,
    /// `User#can_masquerade?`'s permission checks on the root account
    root_masq_subset: bool,
    login_perms: Vec<crate::routes::users::show_page::LoginPerms>,
}

async fn user_rights(
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    target: i64,
    logins: &[cdb::LoginPseudonymRow],
) -> Result<UserRights, Fallback> {
    let cid = ctx.course.id;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let mut accounts = vec![
        AccountId(shell.root.id),
        AccountId(shell.site_admin),
        AccountId(ctx.course.root_account_id),
        AccountId(ctx.course.account_id),
    ];
    let mut login_acct_ids: Vec<i64> = logins.iter().map(|p| p.account_id).collect();
    login_acct_ids.sort_unstable();
    login_acct_ids.dedup();
    accounts.extend(login_acct_ids.iter().copied().map(AccountId));
    accounts.sort_unstable_by_key(|a| a.0);
    accounts.dedup();
    let facts = load(
        pool,
        &Scope {
            users: vec![UserId(me), UserId(target)],
            accounts,
            courses: vec![CourseId(cid)],
        },
    )
    .await?;
    let login_accts: std::collections::HashMap<i64, sdb::ShowLoginAccount> = sdb::show_login_accounts(pool, &login_acct_ids)
        .await?
        .into_iter()
        .map(|a| (a.id, a))
        .collect();
    let mut provider_ids: Vec<i64> = logins.iter().filter_map(|p| p.authentication_provider_id).collect();
    provider_ids.sort_unstable();
    provider_ids.dedup();
    let provider_types: std::collections::HashMap<i64, String> =
        sdb::show_auth_provider_types(pool, &provider_ids).await?.into_iter().collect();
    let Some(t) = facts.users.get(&UserId(target)) else {
        return Err(Fallback::NOT_FOUND);
    };
    let env = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let me_id = Some(UserId(me));
    let root_id = AccountId(shell.root.id);
    let site_id = AccountId(shell.site_admin);
    let root_target = canvas_flags::Target::account(&env, shell.root.id).await?;
    let course_admin_masq_check = env.feature_enabled(&root_target, "course_admin_role_masquerade_permission_check").await?;
    let r = PolicyFlags::new(&req.ctx.app.flags)
        .settle(&env, |flags| {
            let p = Policy::new(&facts, flags, now);
            let g = |r: &str| p.grants(t, me_id, r);
            let ra = p.account(root_id);
            let sa = p.account(site_id);
            UserRights {
                read: g("read"),
                read_profile: g("read_profile"),
                read_reports: g("read_reports"),
                remove_avatar: g("remove_avatar"),
                view_statistics: g("view_statistics"),
                manage: g("manage"),
                manage_user_details: g("manage_user_details"),
                rename: g("rename"),
                merge: g("merge"),
                generate_observer_pairing_code: g("generate_observer_pairing_code"),
                view_user_generated_access_tokens: g("view_user_generated_access_tokens"),
                root_manage_user_logins: p.grants(ra, me_id, "manage_user_logins"),
                root_manage_sis: p.grants(ra, me_id, "manage_sis"),
                root_read_sis: p.grants(ra, me_id, "read_sis"),
                root_become_user: p.grants(ra, me_id, "become_user"),
                root_manage_site_settings: p.grants(ra, me_id, "manage_site_settings"),
                site_admin_logins: p.grants(sa, me_id, "manage_user_logins"),
                root_subset: p.has_subset_of_account_permissions(UserId(target), me_id, root_id),
                reset_mfa: g("reset_mfa"),
                root_masq_subset: p.has_subset_of_account_permissions_for_masquerade(UserId(target), me_id, root_id)
                    && (!course_admin_masq_check
                        || p.includes_subset_of_course_admin_permissions(UserId(target), me_id, root_id)),
                login_perms: crate::routes::users::show_page::login_perms(
                    &p, logins, &login_accts, &provider_types, target, me, g("read"),
                ),
            }
        })
        .await?;
    Ok(r)
}

/// `AvatarHelper.avatar_url_for_user(user, request, root_account:)` for a
/// viewer whose root has avatars on (`avatar_image_attrs`' URL).
pub(crate) async fn avatar_url(req: &Req, shell: &Shell, u: &cdb::RosterUserRow) -> Result<String, Fallback> {
    let origin = req.base_url();
    let fallback = format!("{origin}/images/messages/avatar-50.png");
    let settings = Settings::parse(shell.root.settings.as_deref());
    // `root_account.settings[:avatars] || "enabled"`, compared as a String
    let setting = match settings.get("avatars") {
        None => "enabled",
        Some(v) => v.as_str().unwrap_or(""),
    };
    if setting == "disabled" {
        return Ok(fallback);
    }
    let source = u.avatar_image_source.as_deref();
    let approved = u.avatar_state.as_deref() == Some("approved");
    let pool = req.ctx.app.db.default_pool();
    let mut url = None;
    if setting == "enabled" || (setting == "enabled_pending" && approved) || setting == "sis_only" {
        // `avatar_location`
        url = match u.avatar_image_url.as_deref() {
            Some(image)
                if matches!(source, Some("attachment" | "external"))
                    && crate::routes::users::profile_api::file_association_access_any_ctx(&req.ctx, u.id).await? =>
            {
                Some(canvas_serializers::avatar::avatar_location(u.id, image).unwrap_or_else(|| image.into()))
            }
            other => other.map(str::to_string),
        };
    }
    if url.is_none() && setting == "enabled" && source == Some("gravatar") {
        let email = canvas_db::serializer_rows::emails(pool, &[u.id]).await?.pop().map(|(_, e)| e);
        url = Some(canvas_serializers::avatar::gravatar_url(email.as_deref(), 50, Some(&fallback), &origin));
    }
    let Some(mut url) = url else { return Ok(fallback) };
    // a stored URL on this root's own domain becomes a relative path
    if let Some(rest) = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://"))
        && let Some((host, path)) = rest.split_once('/')
        && path.strip_prefix("images/thumbnails/").is_some_and(|p| !p.is_empty())
        && host == req.test_host.as_deref().unwrap_or("localhost")
        && canvas_db::accounts::special(pool, "default").await?.is_some_and(|a| a.id == shell.root.id)
    {
        url = format!("/{path}");
    }
    // a relative URL gets the request's base URL
    if !url.is_empty() && !url.starts_with("http://") && !url.starts_with("https://") {
        url = format!("{origin}{url}");
    }
    Ok(url)
}

pub(crate) async fn profile_avatar(
    req: &Req,
    shell: &Shell,
    user: &cdb::RosterUserRow,
    short_name: &str,
    reported: bool,
) -> Result<Option<String>, Fallback> {
    // `avatar(@user_data[:id], size: 128, url: nil)` in `shared/_profile_main`
    let avatar = if shell.avatars_enabled {
        let (url, alt) = if reported {
            ("/images/messages/avatar-50.png".to_string(), String::new())
        } else {
            (avatar_url(req, shell, user).await?, short_name.to_string())
        };
        Some(format!(
            "<div class=\"image-block-image profile-avatar-wrapper\">\n<span class=\"fs-exclude avatar \" style=\"background-image: url({});width: 128px;height: 128px\"><span class=\"screenreader-only\">{}</span></span>\n</div>\n",
            esc(&url),
            esc(&alt)
        ))
    } else {
        None
    };
    Ok(avatar)
}

pub(crate) async fn profile_main(
    message_course: Option<i64>,
    req: &Req,
    shell: &Shell,
    target: i64,
    avatar: Option<&str>,
    own_profile: &mut Option<Option<Map<String, Value>>>,
) -> Result<String, Fallback> {
    let me = shell.user.id;
    let pool = req.ctx.app.db.default_pool();
    // ---- `shared/_profile_main` (legacy header block)
    let content = if me == target {
        // the owner's: editable, with `ENV.PROFILE` and `ENV.folder_id`
        let own = crate::routes::users::own_profile_main(req, shell).await?;
        *own_profile = Some(own.profile);
        own.main_html
    } else {
        let profile_target = canvas_db::users_rows::find_user_for_profile_settings(pool, target)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let form = crate::routes::users::other_profile_form(req, shell, &profile_target, true, message_course).await?;
        let mut c = String::from("<div class=\"header-block legacy\">\n<div  class=\"account-info-block\">\n");
        c.push_str(avatar.unwrap_or(""));
        c.push_str(&form);
        c.push_str("</div>\n<div  class=\"button-area-block\">\n</div>\n</div>\n");
        c
    };

    Ok(content)
}

pub(super) async fn page(
    req: Req,
    shell: Shell,
    ctx: CourseShell,
    target: i64,
    headers: &axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let cid = ctx.course.id;
    let me = shell.user.id;
    let base = req.base_url();
    let now = req.ctx.clock.now_naive();
    let zone = shell.zone()?;
    let root_settings = Settings::parse(shell.root.settings.as_deref());
    let pronouns_allowed = root_settings.truthy("can_add_pronouns");
    // `@domain_root_account.enable_profiles?`: `context/new_roster_user`
    let profiles = root_settings.truthy("enable_profiles");

    let facts = cdb::roster_user_facts(pool, cid, me, target, shell.root.id).await?;
    // `Course#enrollment_visibility_level_for`: `:full` / `:sections` for admins,
    // else `:limited` / `:sections_limited`.
    let is_admin = ctx.can("read_as_admin");
    let has_admin = is_admin
        || ctx.can("view_all_grades")
        || ctx.can("manage_grades")
        || ctx.can("manage_students")
        || ctx.can("allow_course_admin_actions");
    let mut vis = canvas_db::serializer_rows::visibilities(pool, cid, me).await?;
    vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let viewer_sections = (!vis.is_empty() && vis.iter().all(|v| v.1))
        .then(|| vis.iter().map(|v| v.0).collect::<Vec<_>>());
    let enrollments: Vec<RosterUserEnrollment> = cdb::roster_user_enrollments_in_sections(
        pool,
        cid,
        target,
        is_admin,
        !is_admin,
        !has_admin,
        viewer_sections.as_deref(),
    )
    .await?;
    let Some(membership) = enrollments.first().cloned() else {
        return redirect_with_flash(
            &req,
            headers,
            &format!("{base}/courses/{cid}/users"),
            "That user does not exist or is not currently a member of this course",
        );
    };
    let mut user = cdb::roster_user_row(pool, target)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    user.pronouns = translate_pronouns(&shell.locale, user.pronouns.as_deref(), pronouns_allowed);
    let login_rows = cdb::login_pseudonyms(pool, target).await?;
    let rights = user_rights(&req, &shell, &ctx, target, &login_rows).await?;
    // `roster_user_custom_links`: only `TOOL_IDS` (admin-analytics) tools count
    let mut custom_links = String::new();
    if facts.target_has_been_student {
        let chain: Vec<i64> = cdb::account_chain(pool, ctx.course.account_id).await?.iter().map(|a| a.id).collect();
        let tools = crate::page::rce::external_tools_display_hashes(
            pool, &base, "student_context_card", crate::page::rce::ToolContext::Course(cid), &chain, &[],
            |right| ctx.try_can(right),
        ).await?;
        let class = if profiles { " class=\"btn button-sidebar-wide\"" } else { "" };
        for tool in tools.iter().filter(|t| t["tool_id"] == "admin-analytics") {
            let url = esc(tool["base_url"].as_str().unwrap_or_default());
            let icon = esc(tool["canvas_icon_class"].as_str().unwrap_or("icon-lti"));
            let title = esc(tool["title"].as_str().unwrap_or_default());
            custom_links.push_str(&format!(
                "<a href=\"{url}&amp;student_id={target}\"{class}>\n<i class=\"{icon}\" aria-hidden=\"true\"></i>\n{title}\n</a>\n"
            ));
        }
    }

    let can_manage_students = ctx.can("manage_students");
    let can_manage_admins = ctx.can("allow_course_admin_actions");
    let show_name = can_manage_students || can_manage_admins;
    let show_logins = show_name && (rights.manage || rights.manage_user_details);

    let (logins, site_admin_login_env) = if show_logins {
        let site_env = if rights.site_admin_logins {
            let roots = sdb::active_root_accounts(pool).await?;
            let policies: Map<String, Value> = roots
                .iter()
                .map(|(id, _, st)| (id.to_string(), crate::routes::users::password_policy_json(st.as_deref())))
                .collect();
            let mut options: Vec<(String, i64)> = roots
                .iter()
                .map(|(id, name, _)| (name.clone().unwrap_or_else(|| format!("Unnamed Account ({id})")), *id))
                .collect();
            // as users#show: `sort_by(&:first)` over the SQL row order
            options.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            let options: Vec<Value> = options.into_iter().map(|(label, value)| json!({ "label": label, "value": value })).collect();
            Some((Value::Object(policies), Value::Array(options)))
        } else {
            None
        };
        let ps_update = rights.root_manage_user_logins && rights.root_subset && rights.read;
        let when = |t: Option<NaiveDateTime>| match t {
            Some(t) => crate::i18n::datetime_string_event(&shell.locale, zone.utc_to_local(t), zone.utc_to_local(now)),
            None => "never".to_string(),
        };
        let can_reset_mfa = rights.reset_mfa && cdb::user_has_otp_secret(pool, target).await?;
        let html = crate::routes::users::show_page::logins_fieldset(
            &zone,
            &when,
            &base,
            req.test_host.as_deref().unwrap_or("localhost"),
            shell.root.id,
            target,
            &login_rows,
            &rights.login_perms,
            ps_update,
            rights.root_manage_sis && ps_update,
            can_reset_mfa,
        );
        (Some(html), site_env)
    } else {
        (None, None)
    };

    let can_masquerade = target != me && rights.root_become_user && rights.root_masq_subset && !login_rows.is_empty();
    let splittable = if show_name && !profiles && rights.merge {
        let split_days = canvas_db::accounts_ext_rows::setting_get(pool, "user_merge_to_split_time")
            .await?
            .map_or(180, |v| crate::api::paginate::ruby_to_i(&v));
        sdb::show_extras(pool, target, shell.root.id, split_days).await?.splittable
    } else {
        false
    };

    let short_name = user.short_name.clone().or(user.name.clone()).unwrap_or_default();
    let pairing =
        rights.generate_observer_pairing_code && facts.target_has_student_enrollment && facts.root_self_registration;
    let reported = req.ctx.session.as_ref().is_some_and(|s| s.reported_avatars.contains(&target));
    // `@messages`: with profiles, only under the site admin flag
    let show_messages = rights.read_profile && (!profiles || {
        let fenv = FlagEnv {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let sa = canvas_flags::Target::account(&fenv, shell.site_admin).await?;
        fenv.feature_enabled(&sa, "show_recent_messages_on_new_roster_user_page").await?
    });
    let messages = if show_messages && facts.target_has_entries {
        let mc = crate::routes::context_pages::messages::MsgContext { kind: "Course", id: cid, courses: vec![cid] };
        crate::routes::context_pages::messages::recent_in(&req, &shell, &mc, &user, reported && !rights.remove_avatar).await?
    } else {
        String::new()
    };
    let messages = show_messages.then_some(messages.as_str());

    let mut own_profile = None;
    let (right, content) = if profiles {
        let avatar = profile_avatar(&req, &shell, &user, &short_name, reported).await?;
        profiles_view(
            &req,
            &shell,
            &ctx,
            &facts,
            &rights,
            &enrollments,
            &membership,
            target,
            logins.as_deref(),
            pairing,
            &custom_links,
            pool,
            pronouns_allowed,
            &zone,
            avatar.as_deref(),
            &mut own_profile,
            messages,
        )
        .await?
    } else {
        classic_view(
            &req,
            &shell,
            &ctx,
            &facts,
            &rights,
            &enrollments,
            &membership,
            &user,
            target,
            logins.as_deref(),
            pairing,
            &custom_links,
            pool,
            pronouns_allowed,
            &zone,
            can_masquerade,
            splittable,
            reported,
            messages,
        )
        .await?
    };

    // ---- ENV, asset access, page -----------------------------------------
    let hide_sections = facts.active_section_count > 1
        && Settings::parse(facts.course_settings.as_deref()).truthy("hide_sections_on_course_users_page")
        && facts.viewer_active_enrollment_count > 0
        && facts.viewer_active_enrollment_count == facts.viewer_active_student_count;
    // `@domain_root_account.default_time_zone&.name`
    let default_tz = crate::time_parse::account_zone_name(shell.root.default_time_zone.as_deref());
    let mut env = Map::new();
    env.insert("COURSE_ID".into(), json!(cid));
    env.insert("USER_ID".into(), json!(target));
    env.insert(
        "LAST_ATTENDED_DATE".into(),
        membership.last_attended_at.map_or(Value::Null, |t| json!(crate::time_parse::wide_oj_time(&zone, t))),
    );
    env.insert("course".into(), json!({ "id": cid, "hideSectionsOnCourseUsersPage": hide_sections }));
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "can_manage_user_details": rights.manage_user_details,
            "can_view_user_generated_access_tokens": rights.view_user_generated_access_tokens,
        }),
    );
    env.insert("TIMEZONES".into(), crate::routes::accounts::settings_data::timezones(now));
    env.insert("DEFAULT_TIMEZONE_NAME".into(), json!(default_tz));
    env.insert("CONTEXT_USER_DISPLAY_NAME".into(), json!(short_name));
    // `shared/_profile_main` for the viewer's own profile
    let own = own_profile.is_some();
    if let Some(profile) = own_profile {
        if let Some(p) = profile {
            env.insert("PROFILE".into(), Value::Object(p));
        }
        let folder_id = canvas_db::users_rows::get_or_create_profile_pics_folder(pool, me, shell.root.id, now).await?;
        env.insert("folder_id".into(), json!(folder_id));
    }
    if logins.is_some() {
        env.insert(
            "PASSWORD_POLICY".into(),
            crate::routes::users::password_policy_json(shell.root.settings.as_deref()),
        );
        if let Some((policies, options)) = site_admin_login_env {
            env.insert("PASSWORD_POLICIES".into(), policies);
            env.insert("ACCOUNT_SELECT_OPTIONS".into(), options);
        }
    }

    if let Some(res) = crate::page::missing_stream(&req, &shell, cid) {
        return Ok(res);
    }

    // `log_asset_access(@membership, "roster", "roster")`
    let membership_type = cdb::first_course_enrollment_type(pool, cid, me).await?;
    let _ = cdb::log_course_asset_access(
        pool,
        me,
        cid,
        ctx.course.root_account_id,
        &format!("enrollment_{}", membership.id),
        "roster",
        "roster",
        membership_type.as_deref(),
        // `asset_display_name`: an Enrollment shows its user's name
        user.name.as_deref(),
        now,
    )
    .await;

    let title_name = match user.pronouns.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => format!("{short_name} ({p})"),
        None => short_name.clone(),
    };
    let crumb_name = if profiles { &short_name } else { &title_name };
    let course_name = ctx.course.name.clone().unwrap_or_default();
    let mut js_bundles = vec!["user_name", "context_roster_user"];
    let mut css_bundles = vec!["roster_user", "pairing_code"];
    if profiles {
        // `shared/_profile_main`
        js_bundles.push("profile_show");
        css_bundles.extend(["profile_show", "tinymce"]);
    }
    if logins.is_some() {
        js_bundles.push("user_logins");
        css_bundles.push("user_logins");
    }
    // `STUDENT_VIEW_PAGES["context#roster_user"]`
    let student_view_button = ctx.can("use_student_view").then(|| format!("/courses/{cid}/student_view/1"));
    let page = ctx.page(Page {
        title: Some(format!("{title_name}: {course_name}")),
        js_bundles,
        css_bundles,
        env,
        content,
        right_side: Some(right),
        crumbs: vec![
            Crumb::link("People", format!("/courses/{cid}/users")),
            Crumb::link(crumb_name, format!("/courses/{cid}/users/{target}")),
        ],
        active_tab: Some("people".into()),
        body_classes: if profiles { vec!["not-editing"] } else { Vec::new() },
        student_view_button,
        // `known_user` is a `MessageableUser` record: its `as_json` keeps the integer id
        raw_env_keys: if own { vec!["PROFILE.known_user"] } else { vec![] },
        ..Page::default()
    });
    let _ = ContextRef::Course(cid);
    page::render(&req, &shell, page).await
}

#[allow(clippy::too_many_arguments)]
async fn name_partial(
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    user: &cdb::RosterUserRow,
    rights: &UserRights,
    avatars: bool,
    pool: &canvas_db::PgPool,
    target: i64,
    can_masquerade: bool,
    splittable: bool,
    reported: bool,
) -> Result<String, Fallback> {
    let base = req.base_url();
    let cid = ctx.course.id;
    let short = user.short_name.as_deref().or(user.name.as_deref()).unwrap_or("");
    let time_zone = user.time_zone.as_deref().and_then(crate::time_parse::rails_zone_name);
    let mut out = String::from(
        "<fieldset id=\"name_and_email\">\n<legend>Name and Email</legend>\n<table class=\"ic-table\">\n<tr>\n<td>\n<table class=\"profile_table details user_details\">\n",
    );
    out.push_str(&format!(
        "<tr>\n<th>Full Name:</th>\n<td class=\"name\">{}</td>\n</tr>\n<tr>\n<th>Display Name:</th>\n<td class=\"short_name\">{}</td>\n</tr>\n<tr>\n<th>Sortable Name:</th>\n<td class=\"sortable_name\">{}</td>\n</tr>\n",
        esc(user.name.as_deref().unwrap_or("")),
        esc(short),
        esc(user.sortable_name.as_deref().unwrap_or("")),
    ));
    if avatars {
        let (url, alt) = if reported && !rights.remove_avatar {
            ("/images/messages/avatar-50.png".to_string(), String::new())
        } else {
            (avatar_url(req, shell, user).await?, short.to_string())
        };
        out.push_str(&format!(
            "<tr>\n<th>Profile Picture:</th>\n<td>\n<span class=\"avatar_image\">\n<span class=\"fs-exclude avatar \" style=\"background-image: url({})\"><span class=\"screenreader-only\">{}</span></span>\n</span>\n",
            esc(&url),
            esc(&alt),
        ));
        if rights.remove_avatar {
            out.push_str(&format!(
                "<a href=\"{base}/images/users/{target}\" class=\"remove_avatar_picture_link\">Remove avatar picture</a>\n"
            ));
        } else if !reported {
            out.push_str(&format!(
                "<a href=\"{base}/images/users/{target}/report\" class=\"report_avatar_picture_link\">Report inappropriate picture</a>\n"
            ));
        }
        out.push_str("</td>\n</tr>\n");
    }
    if ctx.can("read_email_addresses") {
        let email = cdb::user_primary_email(pool, target).await?;
        out.push_str(&format!(
            "<tr>\n<th>Default Email:</th>\n<td class=\"email\" style=\"word-break: break-all\">{}</td>\n</tr>\n",
            esc(email.as_deref().unwrap_or(""))
        ));
    }
    out.push_str(&format!(
        "<tr>\n<th>Time Zone:</th>\n<td class=\"time_zone\">{}</td>\n</tr>\n",
        esc(time_zone.as_deref().unwrap_or("None"))
    ));
    out.push_str("<td class=\"links\" colspan=\"2\" style=\"text-align: right; font-size: 0.8em; padding-top: 10px;\">\n");
    let mut links: Vec<String> = Vec::new();
    if rights.rename {
        links.push("<a href=\"#\" class=\"edit_user_link\">Edit</a>".into());
    }
    if can_masquerade {
        links.push(format!("<a href=\"/courses/{cid}?become_user_id={target}\"> Act as User</a>"));
    }
    if rights.merge {
        let mut merge = format!(
            "<a class=\"merge_user_link\" href=\"{base}/users/{target}/admin_merge\">Merge with Another User</a>"
        );
        if splittable {
            merge.push_str(&format!(
                "\n| <a class=\"split_user_link\" href=\"{base}/users/{target}/admin_split\">Split Merged Users</a>"
            ));
        }
        links.push(merge);
    }
    if rights.manage_user_details {
        links.push("<div style=\"display: inline;\" id=\"suspend-reactivate-link\"></div>".into());
    }
    if rights.root_manage_site_settings {
        // write-safety: a link, not a write
        links.push(format!("<a class=\"destroy_user_link\" href=\"{base}/api/v1/users/{target}\">Delete from ALL accounts</a>"));
    }
    if !links.is_empty() {
        out.push_str(&links.join("\n|\n"));
        out.push('\n');
    }
    out.push_str("</td>\n</table>\n</td>\n<td>\n</td>\n</tr>\n</table>\n</fieldset>\n<div id=\"edit_user_details_mount_point\"></div>\n");
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn memberships(
    ctx: &CourseShell,
    enrollments: &[RosterUserEnrollment],
    can_manage_students: bool,
    can_manage_admins: bool,
    me: i64,
    now: NaiveDateTime,
    locale: &str,
    zone: &CalTz,
    pronouns_allowed: bool,
    pool: &canvas_db::PgPool,
) -> Result<String, Fallback> {
    let cid = ctx.course.id;
    let mut out = String::from("<fieldset>\n<legend><h3>Membership(s)</h3></legend>\n<table class=\"ic-Table\">\n");
    let course_completed = ctx.course.workflow_state == "completed";
    let sis_admin = ctx.can("manage_account_settings") || ctx.can("manage_sis");
    let fmt_time = |t: NaiveDateTime| {
        crate::i18n::datetime_string_event(locale, zone.utc_to_local(t), zone.utc_to_local(now))
    };
    for e in enrollments {
        let role = if e.role_workflow_state == "built_in" {
            readable_type(&e.kind).to_string()
        } else {
            e.role_name.clone()
        };
        let section = e.section_name.clone().unwrap_or_default();
        out.push_str(&format!(
            "<tr class=\"enrollment\">\n<td>\n<b><a href=\"/courses/{cid}/sections/{}\">{}</a></b>\n<div>\nEnrolled as: {}\n",
            e.course_section_id,
            esc(&section),
            esc(&role)
        ));
        if e.workflow_state == "rejected" {
            out.push_str("(Invitation Declined)\n");
        }
        out.push_str(&format!(
            "</div>\n<div>created {}</div>\n",
            esc(&fmt_time(e.created_at))
        ));
        if e.kind == "ObserverEnrollment" {
            // `context_user_name(@context, enrollment.associated_user)`
            let linked = match (
                e.associated_short_name.as_deref(),
                translate_pronouns(locale, e.associated_pronouns.as_deref(), pronouns_allowed),
            ) {
                (Some(n), Some(p)) => format!("{n} ({p})"),
                (Some(n), None) => n.to_string(),
                (None, _) => String::new(),
            };
            out.push_str(&format!(
                "<div style=\"font-size: 0.8em; padding-left: 20px; {}\" class=\"associated_user\" >\nlinked to <span class=\"associated_user_name\">{}</span>\n</div>\n",
                if e.associated_user_id.is_some() { "" } else { "display: none;" },
                esc(&linked)
            ));
        }
        let completed = e.workflow_state == "completed";
        let inactive = e.workflow_state == "inactive";
        let hidden = |show: bool| if show { "" } else { "display: none;" };
        out.push_str(&format!(
            "<div style=\"font-size: 0.8em; padding-left: 20px; {}\" class=\"completed_at_holder\">\n",
            hidden(completed || inactive)
        ));
        if inactive {
            out.push_str("inactive\n");
        } else if let Some(c) = e.completed_at {
            out.push_str(&format!(
                "completed <span class=\"completed_at\">{}</span>\n",
                esc(&fmt_time(c))
            ));
        } else {
            out.push_str("completed\n");
        }
        out.push_str("</div>\n</td>\n");
        let admin = matches!(e.kind.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment");
        let user_id = enrollment_user(pool, e.id).await?;
        let can_edit = if admin { can_manage_admins && user_id != me } else { can_manage_students };
        if can_edit {
            out.push_str("<td>\n");
            if !course_completed {
                out.push_str(&format!(
                    "<div class=\"conclude_enrollment_link_holder\" style=\"margin-bottom: 5px; {}\">\n<a class=\"conclude_enrollment_link\" href=\"/courses/{cid}/conclude_user/{}\">Conclude this Enrollment</a>\n</div>\n<div class=\"unconclude_enrollment_link_holder\" style=\"margin-bottom: 5px; {}\">\n<a class=\"unconclude_enrollment_link\" href=\"/courses/{cid}/unconclude_user/{}\">Restore this Enrollment</a>\n</div>\n",
                    if completed { "display: none;" } else { "" },
                    e.id,
                    hidden(completed || inactive),
                    e.id,
                ));
            }
            out.push_str("<div>\n");
            if e.sis_batch_id.is_some() && !sis_admin {
                out.push_str("<a href=\"#\" title=\"This enrollment was defined by the university, and can&#39;t be deleted\">Can&#39;t Delete</a>\n");
            } else {
                out.push_str(&format!(
                    "<a class=\"delete_enrollment_link\" href=\"/courses/{cid}/unenroll/{}\">Delete this Enrollment</a>\n",
                    e.id
                ));
            }
            out.push_str("</div>\n</td>\n");
        }
        out.push_str("</tr>\n");
    }
    if can_manage_admins {
        let all_limited = !enrollments.iter().any(|e| !e.limit_privileges_to_course_section);
        let target = enrollment_user(pool, enrollments[0].id).await?;
        out.push_str(&format!(
            "<tr>\n<td>\nPrivileges:\n</td>\n<td>\n<div class=\"elevate_enrollment_link_holder\" style=\"{}\">\nthis user can only view students in their assigned course section(s)\n<div style=\"margin-left: 10px; font-size: 0.8em;\">\n<a href=\"/courses/{cid}/limit_user_grading/{target}\" class=\"elevate_enrollment_link\">let this user see all course users</a>\n</div>\n</div>\n<div class=\"restrict_enrollment_link_holder\" style=\"{}\">\nthis user can view students in any course section\n<div style=\"margin-left: 10px; font-size: 0.8em;\">\n<a href=\"/courses/{cid}/limit_user_grading/{target}\" class=\"restrict_enrollment_link\">limit this user to only see fellow section users</a>\n</div>\n</div>\n</td>\n</tr>\n",
            if all_limited { "" } else { "display: none;" },
            if all_limited { "display: none;" } else { "" },
        ));
    }
    out.push_str("</table>\n");
    if can_manage_admins {
        out.push_str("<div id=\"student_last_attended__component\"></div>\n");
    }
    out.push_str("</fieldset>\n");
    Ok(out)
}

/// `flash[:error] = msg; redirect_to context_users_url`: the flash rides in
/// the session cookie (as `assignments#show` does it).
fn redirect_with_flash(req: &Req, headers: &axum::http::HeaderMap, loc: &str, msg: &str) -> Result<Response, Fallback> {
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
    res.headers_mut().append(axum::http::header::SET_COOKIE, cookie);
    Ok(res)
}

/// ActiveSupport JSON with HTML entities escaped (`<`, `>`, `&`).
fn as_json(v: &Value) -> String {
    v.to_string().replace('<', "\\u003c").replace('>', "\\u003e").replace('&', "\\u0026")
}

fn ts(zone: &CalTz, t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |t| json!(crate::time_parse::oj_time(zone, t)))
}

async fn enrollment_user(pool: &canvas_db::PgPool, enrollment_id: i64) -> Result<i64, Fallback> {
    cdb::enrollment_user_id(pool, enrollment_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)
}

/// `context/roster_user.html.erb`: the right side and content.
#[allow(clippy::too_many_arguments)]
async fn classic_view(
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    facts: &cdb::RosterUserFacts,
    rights: &UserRights,
    enrollments: &[RosterUserEnrollment],
    membership: &RosterUserEnrollment,
    user: &cdb::RosterUserRow,
    target: i64,
    logins: Option<&str>,
    pairing: bool,
    custom_links: &str,
    pool: &canvas_db::PgPool,
    pronouns_allowed: bool,
    zone: &CalTz,
    can_masquerade: bool,
    splittable: bool,
    reported: bool,
    messages: Option<&str>,
) -> Result<(String, String), Fallback> {
    let cid = ctx.course.id;
    let me = shell.user.id;
    let base = req.base_url();
    let has_admin = ctx.can("read_as_admin")
        || ctx.can("view_all_grades")
        || ctx.can("manage_grades")
        || ctx.can("manage_students")
        || ctx.can("allow_course_admin_actions");
    let can_manage_students = ctx.can("manage_students");
    let can_manage_admins = ctx.can("allow_course_admin_actions");
    let show_name = can_manage_students || can_manage_admins;
    let short_name = user.short_name.clone().or(user.name.clone()).unwrap_or_default();
    let name = user.name.clone().unwrap_or_default();
    // ---- right side -------------------------------------------------------
    let mut right = String::from(
        "<h2>More About This User</h2>\n<div class=\"page-action-list rs-margin-bottom\" id=\"right_nav\">\n",
    );
    let read_grades = me == target
        || ((ctx.can("manage_grades") || ctx.can("view_all_grades")) && has_admin)
        || facts.viewer_observes_target;
    if read_grades && membership.kind == "StudentEnrollment" {
        right.push_str(&format!(
            "<a href=\"/courses/{cid}/grades/{target}\">\n<i class=\"icon-check-plus\" aria-hidden=\"true\"></i>\nGrades\n</a>\n"
        ));
    }
    if ctx.can("send_messages") {
        // `message_user_path`: Canvas leaves `user_name` unescaped in the query
        right.push_str(&format!(
            "<a href=\"/conversations?context_id=course_{cid}&amp;user_id={target}&amp;user_name={}\">\n<i class=\"icon-email\" aria-hidden=\"true\"></i>\nSend Message\n</a>\n",
            esc(&name)
        ));
    }
    let reports = ctx.can("read_reports") && ctx.can("view_all_grades");
    if facts.target_is_instructor && rights.read_reports && reports {
        right.push_str(&format!(
            "<a href=\"{base}/users/{target}/teacher_activity/course/{cid}\">\n<i class=\"icon-chat\" aria-hidden=\"true\"></i>\nStudent Interactions Report\n</a>\n"
        ));
    } else if facts.target_has_been_student && facts.viewer_is_instructor && reports {
        right.push_str(&format!(
            "<a href=\"{base}/users/{me}/teacher_activity/student/{target}\">\n<i class=\"icon-chat\" aria-hidden=\"true\"></i>\nInteractions Report\n</a>\n"
        ));
    }
    if ctx.can("read_reports") {
        right.push_str(&format!(
            "<a href=\"/courses/{cid}/users/{target}/usage\">\n<i class=\"icon-clock\" aria-hidden=\"true\"></i>\nAccess Report\n</a>\n"
        ));
    }
    if facts.course_has_outcomes && ctx.can("manage") {
        right.push_str(&format!(
            "<a href=\"/courses/{cid}/outcomes/users/{target}\">\n<i class=\"icon-outcomes\" aria-hidden=\"true\"></i>\nOutcomes Report\n</a>\n"
        ));
    }
    if rights.view_statistics {
        right.push_str(&format!(
            "<a href=\"/users/{target}\">\n<i class=\"icon-user\" aria-hidden=\"true\"></i>\nUser Account Details\n</a>\n"
        ));
    }
    right.push_str(custom_links);
    if pairing {
        right.push_str("<div id=\"pairing-code\"></div>\n");
    }
    right.push_str(&format!(
        "</div>\n<a href=\"/about/{me}\" class=\"profile_url\" style=\"display: none;\">&nbsp;</a>\n<h2>Registered Web Services</h2>\n<div>\n"
    ));
    use crate::routes::users::profile_settings::{profile_services, service_icon, service_link, service_title};
    let services = profile_services(&req.ctx, target, false, shell.root.allowed_services.as_deref()).await?;
    if services.is_empty() {
        right.push_str(&format!(
            "<p>\n{} hasn&#39;t linked any external services to their account yet.\n</p>\n",
            esc(&short_name)
        ));
        if me == target {
            right.push_str(&format!(
                "<p>\nYou haven&#39;t linked your user profile to any external services. You can link your Canvas account to services like X.com. This will make it easier for fellow course and group members to link up with you outside of class.\n</p>\n<p>\n<a href=\"/about/{me}#registered_web_services\" class=\"btn btn-primary\"><i class=\"icon-link\"></i> Link web services to my account</a>\n</p>\n"
            ));
        }
    } else {
        let scope = canvas_policy::enrollment_facts::GroupScope {
            users: vec![UserId(me), UserId(target)],
            courses: vec![CourseId(cid)],
            enrollments: vec![membership.id],
            ..Default::default()
        };
        let call = crate::api::Call {
            ctx: req.ctx.clone(), params: crate::api::Params::from_query(""),
            enc: crate::api::Encoding::default(), origin: req.base_url(),
        };
        let mut perm = super::Perm::load(&call, &scope).await?;
        let (read, shown) = perm.ask(|p| {
            let facts = &p.facts.group_facts;
            (facts.enrollments.get(&membership.id).is_some_and(|e| p.grants(e, Some(UserId(me)), "read_services")),
             facts.user_show_services.get(&UserId(target)) == Some(&true))
        }).await?;
        right.push_str("<p>\n");
        if read {
            for service in &services {
                let name = esc(&service_title(&service.service));
                let link = esc(&service_link(service));
                let src = esc(&service_icon(&req.scheme, &service.service));
                right.push_str(&format!("<a href=\"{link}\" title=\"{name}\" class=\"no-hover\"><img alt=\"{name}\" src=\"{src}\" /></a>\n"));
            }
        } else {
            right.push_str(&format!("{}&#39;s registered services are not visible to you at this time.\n", esc(&short_name)));
        }
        right.push_str("</p>\n");
        if target == me && !shown {
            right.push_str("<p>\nYou haven&#39;t enabled your list of registered services. Enabling this list will let fellow course and group members more easily link up with you outside of class.\n</p>\n<p>\n<input type=\"checkbox\" id=\"show_user_services\" class=\"show_user_services_checkbox\"/><label for=\"show_user_services\">Let fellow course/group members see which services I&#39;ve linked to my profile</label>\n</p>\n");
        }
    }
    right.push_str("</div>\n");

    // ---- content ----------------------------------------------------------
    let mut content = format!("<h1>{} ", esc(&name));
    if let Some(p) = user.pronouns.as_deref().filter(|p| !p.is_empty()) {
        content.push_str(&format!("<i>({})</i>", esc(p)));
    }
    content.push_str("</h1>\n");
    let avatars = shell.avatars_enabled;
    if show_name {
        content.push_str(
            &name_partial(
                req,
                shell,
                ctx,
                user,
                rights,
                avatars,
                pool,
                target,
                can_masquerade,
                splittable,
                reported,
            )
            .await?,
        );
        content.push_str("<a href=\"#\" class=\"more_user_information_link\">more user details...</a>\n<div class=\"more_user_information\" style=\"display: none;\">\n");
        content.push_str(
            &memberships(
                ctx,
                enrollments,
                can_manage_students,
                can_manage_admins,
                me,
                req.ctx.clock.now_naive(),
                &shell.locale,
                zone,
                pronouns_allowed,
                pool,
            )
            .await?,
        );
        if let Some(l) = logins {
            content.push_str(l);
        }
        content.push_str("</div>\n<div style=\"margin-bottom: 10px;\">&nbsp;</div>\n");
    } else if avatars {
        let (url, alt) = if reported && !rights.remove_avatar {
            ("/images/messages/avatar-50.png".to_string(), String::new())
        } else {
            (avatar_url(req, shell, user).await?, short_name.clone())
        };
        content.push_str(&format!(
            "<div style=\"margin-bottom: 20px;\">\n<span class=\"fs-exclude avatar \" style=\"background-image: url({})\"><span class=\"screenreader-only\">{}</span></span>\n",
            esc(&url),
            esc(&alt)
        ));
        if rights.remove_avatar {
            content.push_str("<a href=\"#\" class=\"remove_avatar_picture_link\">Remove avatar picture</a>\n");
        } else if !reported {
            content.push_str(&format!(
                "<a href=\"{base}/images/users/{target}/report\" class=\"report_avatar_picture_link\">Report inappropriate picture</a>\n"
            ));
        }
        content.push_str("</div>\n");
    }
    if rights.view_user_generated_access_tokens {
        content.push_str("<fieldset id=\"access_tokens\">\n<legend>Access Tokens</legend>\n<div id=\"user_access_tokens_react_mount_point\"></div>\n</fieldset>\n");
    }
    if let Some(messages) = messages {
        let messages = if messages.is_empty() { "No Messages" } else { messages };
        content.push_str(&format!("<h2>Recent Messages</h2>\n{messages}\n"));
    }

    Ok((right, content))
}

/// `context/new_roster_user.html.erb` (profiles on): the right nav, the
/// other-user `shared/_profile_main` (legacy header block), the memberships
/// with `users/_logins`, and Recent Messages when Rails loads them.
#[allow(clippy::too_many_arguments)]
async fn profiles_view(
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    facts: &cdb::RosterUserFacts,
    rights: &UserRights,
    enrollments: &[RosterUserEnrollment],
    membership: &RosterUserEnrollment,
    target: i64,
    logins: Option<&str>,
    pairing: bool,
    custom_links: &str,
    pool: &canvas_db::PgPool,
    pronouns_allowed: bool,
    zone: &CalTz,
    avatar: Option<&str>,
    own_profile: &mut Option<Option<Map<String, Value>>>,
    messages: Option<&str>,
) -> Result<(String, String), Fallback> {
    let cid = ctx.course.id;
    let me = shell.user.id;
    let base = req.base_url();
    let now = req.ctx.clock.now_naive();
    let fmt_time = |t: NaiveDateTime| {
        crate::i18n::datetime_string_event(&shell.locale, zone.utc_to_local(t), zone.utc_to_local(now))
    };
    let has_admin = ctx.can("read_as_admin")
        || ctx.can("view_all_grades")
        || ctx.can("manage_grades")
        || ctx.can("manage_students")
        || ctx.can("allow_course_admin_actions");

    // ---- right side
    let mut right = String::from("<div id=\"right_nav\">\n");
    let read_grades = me == target
        || ((ctx.can("manage_grades") || ctx.can("view_all_grades")) && has_admin)
        || facts.viewer_observes_target;
    if read_grades && matches!(membership.kind.as_str(), "StudentEnrollment" | "StudentViewEnrollment") {
        right.push_str(&format!(
            "<a class=\"btn button-sidebar-wide\" href=\"/courses/{cid}/grades/{target}\">\n<i class=\"icon-check-plus\" aria-hidden=\"true\"></i>\nStudent Grades\n</a>\n"
        ));
    }
    let reports = ctx.can("read_reports") && ctx.can("view_all_grades");
    if facts.target_is_instructor && rights.read_reports && reports {
        right.push_str(&format!(
            "<a href=\"{base}/users/{target}/teacher_activity/course/{cid}\" class=\"btn button-sidebar-wide\">\n<i class=\"icon-chat\" aria-hidden=\"true\"></i>\nStudent Interactions Report\n</a>\n"
        ));
    } else if facts.target_has_been_student && facts.viewer_is_instructor && reports {
        right.push_str(&format!(
            "<a href=\"{base}/users/{me}/teacher_activity/student/{target}\" class=\"btn button-sidebar-wide\">\n<i class=\"icon-chat\" aria-hidden=\"true\"></i>\nInteractions Report\n</a>\n"
        ));
    }
    if ctx.can("read_reports") {
        right.push_str(&format!(
            "<a href=\"/courses/{cid}/users/{target}/usage\" class=\"btn button-sidebar-wide\">\n<i class=\"icon-clock\" aria-hidden=\"true\"></i>\nAccess Report\n</a>\n"
        ));
    }
    if facts.course_has_outcomes && ctx.can("manage") {
        right.push_str(&format!(
            "<a href=\"/courses/{cid}/outcomes/users/{target}\" class=\"btn button-sidebar-wide\">\n<i class=\"icon-outcomes\" aria-hidden=\"true\"></i>\nOutcomes Report\n</a>\n"
        ));
    }
    if rights.view_statistics {
        right.push_str(&format!(
            "<a href=\"/users/{target}\" class=\"btn button-sidebar-wide\">\n<i class=\"icon-user\" aria-hidden=\"true\"></i>\nUser Account Details\n</a>\n"
        ));
    }
    right.push_str(custom_links);
    if pairing {
        right.push_str("<div id=\"pairing-code\"></div>\n");
    }
    right.push_str(&format!("</div>\n<a href=\"/about/{me}\" class=\"profile_url\" style=\"display: none;\">&nbsp;</a>\n"));

    let mut content = profile_main(Some(cid), req, shell, target, avatar, own_profile).await?;

    // ---- memberships
    let can_manage_students = ctx.can("manage_students");
    let can_manage_admins = ctx.can("allow_course_admin_actions");
    if can_manage_students || can_manage_admins {
        content.push_str("<div class=\"more_user_information\">\n<fieldset>\n<legend>\n<h4 class=\"profileHeader\">\nMembership(s)\n</h4>\n</legend>\n<table class=\"ic-Table--condensed\">\n");
        let course_completed = ctx.course.workflow_state == "completed";
        let sis_admin = ctx.can("manage_account_settings") || ctx.can("manage_sis");
        let mut sorted: Vec<&RosterUserEnrollment> = enrollments.iter().collect();
        sorted.sort_by_key(|e| e.id);
        for e in sorted {
            let role = if e.role_workflow_state == "built_in" { readable_type(&e.kind).to_string() } else { e.role_name.clone() };
            let section = e.section_name.clone().unwrap_or_default();
            content.push_str(&format!(
                "<tr class=\"enrollment\">\n<td scope=\"row\" style=\"width: 30%;\">\n<a href=\"/courses/{cid}/sections/{}\">{}</a>\n</td>\n<td style=\"width: 50%;\">\nEnrolled as: {}\n",
                e.course_section_id,
                esc(&section),
                esc(&role)
            ));
            if e.workflow_state == "rejected" {
                content.push_str("(Invitation Declined)\n");
            }
            content.push_str(&format!(
                "<br />\nCreated {}\n",
                esc(&fmt_time(e.created_at))
            ));
            if e.kind == "ObserverEnrollment" {
                let linked = match (
                    e.associated_short_name.as_deref(),
                    translate_pronouns(&shell.locale, e.associated_pronouns.as_deref(), pronouns_allowed),
                ) {
                    (Some(n), Some(p)) => format!("{n} ({p})"),
                    (Some(n), None) => n.to_string(),
                    (None, _) => String::new(),
                };
                content.push_str(&format!(
                    "<br />\nLinked to <span class=\"associated_user_name\">{}</span>\n",
                    esc(&linked)
                ));
            }
            let completed = e.workflow_state == "completed";
            let completed_at = e.completed_at.map(&fmt_time).unwrap_or_default();
            content.push_str(&format!(
                "<div class=\"completed_at_holder\" style=\"{}\">\nCompleted <span class=\"completed_at\">{}</span>\n</div>\n</td>\n<td style=\"width: 70px;\">\n",
                if completed { "" } else { "display: none;" },
                esc(&completed_at)
            ));
            let admin = matches!(e.kind.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment");
            let user_id = enrollment_user(pool, e.id).await?;
            let can_edit = if admin { can_manage_admins && user_id != me } else { can_manage_students };
            if can_edit {
                if !course_completed {
                    content.push_str(&format!(
                        "<div class=\"conclude_enrollment_link_holder\" style=\"{}\">\n<a class=\"conclude_enrollment_link\" href=\"/courses/{cid}/conclude_user/{}\">Conclude</a>\n</div>\n<div class=\"unconclude_enrollment_link_holder\" style=\"{}\">\n<a class=\"unconclude_enrollment_link\" href=\"/courses/{cid}/unconclude_user/{}\">Restore</a>\n</div>\n",
                        if completed { "display: none;" } else { "" },
                        e.id,
                        if completed || e.workflow_state == "inactive" { "" } else { "display: none;" },
                        e.id,
                    ));
                }
                content.push_str("</td>\n<td style=\"width: 70px;\">\n<div>\n");
                if e.sis_batch_id.is_some() && !sis_admin {
                    content.push_str("<a href=\"#\" title=\"This enrollment was defined by the university, and can&#39;t be deleted\">Can&#39;t Delete</a>\n");
                } else {
                    content.push_str(&format!("<a class=\"delete_enrollment_link\" href=\"/courses/{cid}/unenroll/{}\">Delete</a>\n", e.id));
                }
                content.push_str("</div>\n</td>\n");
            }
            content.push_str("</tr>\n");
        }
        if can_manage_admins {
            let all_limited = !enrollments.iter().any(|e| !e.limit_privileges_to_course_section);
            content.push_str(&format!(
                "<tr id=\"priveleges\">\n<td scope=\"row\">\nPrivileges:\n</td>\n<td colspan=\"2\">\n<div class=\"elevate_enrollment_link_holder\" style=\"{}\">\nthis user can only view students in their assigned course section(s)<br/>\n<a href=\"/courses/{cid}/limit_user_grading/{target}\" class=\"elevate_enrollment_link\">let this user see all course users</a>\n</div>\n<div class=\"restrict_enrollment_link_holder\" style=\"{}\">\nthis user can view students in any course section<br/>\n<a href=\"/courses/{cid}/limit_user_grading/{target}\" class=\"restrict_enrollment_link\">limit this user to only see fellow section users</a>\n</div>\n</td>\n</tr>\n",
                if all_limited { "" } else { "display: none;" },
                if all_limited { "display: none;" } else { "" },
            ));
        }
        content.push_str("</table>\n");
        if can_manage_admins {
            content.push_str("<div id=\"student_last_attended__component\"></div>\n");
        }
        content.push_str("</fieldset>\n");
        if let Some(l) = logins {
            content.push_str(l);
        }
        content.push_str("</div>\n");
    }

    if let Some(messages) = messages {
        let messages = if messages.is_empty() { "No Messages" } else { messages };
        content.push_str(&format!("<div class=\"more_user_information\">\n<fieldset>\n<legend>\n<h4 class=\"profileHeader\">\nRecent Messages\n</h4>\n</legend>\n{messages}\n</fieldset>\n</div>\n"));
    }
    Ok((right, content))
}
