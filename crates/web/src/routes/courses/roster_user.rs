//! `GET /courses/:course_id/users/:id` (`context#roster_user`, Course branch)
//! rendering `context/roster_user.html.erb` (classic) and
//! `context/new_roster_user.html.erb` (profiles) with `users/_name` and
//! `users/_logins`.

use std::sync::OnceLock;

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

/// `I18nTimeZone.all.map { |tz| { name:, name_with_hour_offset: tz.to_s } }`,
/// dumped from Rails (en); regenerate with
/// `rust/scripts/courses/w12-roster-user/timezones.rb`.
fn timezones() -> &'static Value {
    static TZ: OnceLock<Value> = OnceLock::new();
    TZ.get_or_init(|| serde_json::from_str(include_str!("timezones.json")).expect("timezones.json"))
}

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
}

async fn user_rights(req: &Req, shell: &Shell, ctx: &CourseShell, target: i64) -> Result<UserRights, Fallback> {
    let cid = ctx.course.id;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let facts = load(
        pool,
        &Scope {
            users: vec![UserId(me), UserId(target)],
            accounts: vec![
                AccountId(shell.root.id),
                AccountId(shell.site_admin),
                AccountId(ctx.course.root_account_id),
                AccountId(ctx.course.account_id),
            ],
            courses: vec![CourseId(cid)],
        },
    )
    .await?;
    let Some(t) = facts.users.get(&UserId(target)) else {
        return Err(Fallback("roster_user target user facts"));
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
            }
        })
        .await?;
    Ok(r)
}

/// `AvatarHelper#avatar_image_attrs` URL for the target under the root
/// account's avatar setting.
pub(crate) fn avatar_url(req: &Req, shell: &Shell, u: &cdb::RosterUserRow) -> Result<String, Fallback> {
    let default = format!("{}/images/messages/avatar-50.png", req.base_url());
    let settings = Settings::parse(shell.root.settings.as_deref());
    let setting = match settings.get("avatars") {
        None => "enabled",
        Some(v) => v.as_str().ok_or(Fallback("roster_user avatar setting"))?,
    };
    let approved = u.avatar_state.as_deref() == Some("approved");
    let use_stored = match setting {
        "enabled" | "sis_only" => true,
        "enabled_pending" => approved,
        "disabled" => false,
        _ => return Err(Fallback("roster_user avatar setting")),
    };
    match u.avatar_image_url.as_deref().filter(|s| !s.is_empty() && use_stored) {
        None => Ok(default),
        Some(img) if img.contains("/images/thumbnails/") || img.contains("/files/") || img.contains("gravatar") => {
            Err(Fallback("roster_user avatar attachment or gravatar"))
        }
        Some(img) if img.starts_with("http://") || img.starts_with("https://") => Ok(img.to_string()),
        Some(img) => Ok(format!("{}{img}", req.base_url())),
    }
}

pub(crate) fn profile_avatar(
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
            (avatar_url(req, shell, user)?, short_name.to_string())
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
    if facts.viewer_temporary {
        return Err(Fallback("roster_user temporary enrollment viewer"));
    }

    // `Course#enrollment_visibility_level_for`: `:full` / `:sections` for admins,
    // else `:limited` / `:sections_limited`.
    let is_admin = ctx.can("read_as_admin");
    let has_admin = is_admin
        || ctx.can("view_all_grades")
        || ctx.can("manage_grades")
        || ctx.can("manage_students")
        || ctx.can("allow_course_admin_actions");
    let section_limited = facts.viewer_enrollment_count > 0
        && facts.viewer_section_limited_count == facts.viewer_enrollment_count;
    let viewer_sections = if section_limited {
        Some(cdb::roster_user_viewer_section_ids(pool, cid, me).await?)
    } else {
        None
    };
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
    if enrollments.iter().any(|e| e.temporary_enrollment_source_user_id.is_some()) {
        return Err(Fallback("roster_user temporary enrollment"));
    }
    let mut user = cdb::roster_user_row(pool, target)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    user.pronouns = translate_pronouns(&shell.locale, user.pronouns.as_deref(), pronouns_allowed);
    if facts.any_user_services {
        return Err(Fallback("roster_user user services"));
    }
    let rights = user_rights(&req, &shell, &ctx, target).await?;
    if rights.read_profile && facts.target_has_entries {
        return Err(Fallback("roster_user recent messages"));
    }
    if facts.target_has_been_student {
        let tools = canvas_db::page_env_store::active_tools_with_placement(
            pool,
            "Course",
            cid,
            &[ctx.course.account_id, shell.root.id],
            "student_context_card",
        )
        .await?;
        if !tools.is_empty() {
            return Err(Fallback("roster_user custom links"));
        }
    }

    let can_manage_students = ctx.can("manage_students");
    let can_manage_admins = ctx.can("allow_course_admin_actions");
    let show_name = can_manage_students || can_manage_admins;
    let show_logins = show_name && (rights.manage || rights.manage_user_details);

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    if show_name && target != me && rights.root_become_user {
        let root_target = canvas_flags::Target::account(&fenv, shell.root.id).await?;
        if fenv.feature_enabled(&root_target, "course_admin_role_masquerade_permission_check").await? {
            return Err(Fallback("roster_user masquerade course admin check"));
        }
    }

    let login_rows = if show_logins || (show_name && target != me && rights.root_become_user) {
        cdb::login_pseudonyms(pool, target).await?
    } else {
        Vec::new()
    };

    let (logins, site_admin_login_env) = if show_logins {
        if root_settings.get("password_policy").is_some()
            || (target != me && root_settings.truthy("admins_can_change_passwords"))
        {
            return Err(Fallback("roster_user logins custom password policy"));
        }
        if cdb::user_has_otp_secret(pool, target).await? {
            return Err(Fallback("roster_user logins reset_mfa"));
        }
        for p in &login_rows {
            if p.authentication_provider_id.is_some() || p.account_id != shell.root.id {
                return Err(Fallback("roster_user logins sso icon or other root"));
            }
            if p.unique_ids.as_deref().is_some_and(|u| u != "{}") {
                return Err(Fallback("roster_user logins unique_ids"));
            }
        }
        let site_env = if rights.site_admin_logins {
            let roots = sdb::active_root_accounts(pool).await?;
            if roots.iter().any(|(_, _, st)| st.as_deref().is_some_and(|s| s.contains("password_policy"))) {
                return Err(Fallback("roster_user site admin login options password policy"));
            }
            let policies: Map<String, Value> = roots
                .iter()
                .map(|(id, _, _)| (id.to_string(), json!({ "minimum_character_length": "8", "maximum_login_attempts": "10" })))
                .collect();
            let mut options: Vec<(String, i64)> = roots
                .iter()
                .map(|(id, name, _)| (name.clone().unwrap_or_else(|| format!("Unnamed Account ({id})")), *id))
                .collect();
            options.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            if options.windows(2).any(|w| w[0].0 == w[1].0) {
                return Err(Fallback("roster_user site admin login options name ties"));
            }
            let options: Vec<Value> = options.into_iter().map(|(label, value)| json!({ "label": label, "value": value })).collect();
            Some((Value::Object(policies), Value::Array(options)))
        } else {
            None
        };
        let canvas_auth = sdb::canvas_auth_provider_self_registration(pool, shell.root.id).await?.is_some();
        let ps_update = rights.root_manage_user_logins && rights.root_subset && rights.read;
        let ps_manage_sis = rights.root_manage_sis && ps_update;
        let ps_read_sis = rights.root_read_sis;
        let can_add = ps_update;
        let passwordable = target == me && canvas_auth;
        let when = |t: Option<NaiveDateTime>| match t {
            Some(t) => crate::i18n::datetime_string_event(&shell.locale, zone.utc_to_local(t), zone.utc_to_local(now)),
            None => "never".to_string(),
        };
        let html = logins_fieldset(
            &zone,
            &when,
            &base,
            target,
            &login_rows,
            ps_update,
            ps_manage_sis,
            ps_read_sis,
            can_add,
            shell.root.name.as_deref().unwrap_or(""),
            passwordable,
            canvas_auth,
        );
        (Some(html), site_env)
    } else {
        (None, None)
    };

    let can_masquerade = target != me && rights.root_become_user && rights.root_subset && !login_rows.is_empty();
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

    let mut own_profile = None;
    let (right, content) = if profiles {
        let avatar = profile_avatar(&req, &shell, &user, &short_name, reported)?;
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
            pool,
            pronouns_allowed,
            &zone,
            avatar.as_deref(),
            &mut own_profile,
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
            pool,
            pronouns_allowed,
            &zone,
            can_masquerade,
            splittable,
            reported,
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
        ts(&zone, membership.last_attended_at),
    );
    env.insert("course".into(), json!({ "id": cid, "hideSectionsOnCourseUsersPage": hide_sections }));
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "can_manage_user_details": rights.manage_user_details,
            "can_view_user_generated_access_tokens": rights.view_user_generated_access_tokens,
        }),
    );
    env.insert("TIMEZONES".into(), timezones().clone());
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
        // `Canvas::Security::PasswordPolicy.default_policy` (no root override; checked above)
        env.insert(
            "PASSWORD_POLICY".into(),
            json!({ "minimum_character_length": "8", "maximum_login_attempts": "10" }),
        );
        if let Some((policies, options)) = site_admin_login_env {
            env.insert("PASSWORD_POLICIES".into(), policies);
            env.insert("ACCOUNT_SELECT_OPTIONS".into(), options);
        }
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
            (avatar_url(req, shell, user)?, short.to_string())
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

fn login_json(zone: &CalTz, p: &cdb::LoginPseudonymRow) -> Value {
    let stuck: Vec<&str> = p.stuck_sis_fields.as_deref().map_or(vec![], |s| s.split(',').filter(|f| !f.is_empty()).collect());
    let mut m = Map::new();
    m.insert("id".into(), json!(p.id));
    m.insert("user_id".into(), json!(p.user_id));
    m.insert("account_id".into(), json!(p.account_id));
    m.insert("workflow_state".into(), json!(p.workflow_state));
    m.insert("unique_id".into(), json!(p.unique_id));
    m.insert("login_count".into(), json!(p.login_count));
    m.insert("failed_login_count".into(), json!(p.failed_login_count));
    m.insert("last_request_at".into(), ts(zone, p.last_request_at));
    m.insert("last_login_at".into(), ts(zone, p.last_login_at));
    m.insert("current_login_at".into(), ts(zone, p.current_login_at));
    m.insert("last_login_ip".into(), json!(p.last_login_ip));
    m.insert("current_login_ip".into(), json!(p.current_login_ip));
    m.insert("position".into(), json!(p.position));
    m.insert("created_at".into(), ts(zone, Some(p.created_at)));
    m.insert("updated_at".into(), ts(zone, Some(p.updated_at)));
    m.insert("password_auto_generated".into(), json!(p.password_auto_generated));
    m.insert("deleted_at".into(), ts(zone, p.deleted_at));
    m.insert("sis_batch_id".into(), json!(p.sis_batch_id));
    m.insert("sis_user_id".into(), json!(p.sis_user_id));
    m.insert("communication_channel_id".into(), json!(p.communication_channel_id));
    m.insert("sis_communication_channel_id".into(), json!(p.sis_communication_channel_id));
    m.insert("stuck_sis_fields".into(), json!(stuck));
    m.insert("integration_id".into(), json!(p.integration_id));
    m.insert("authentication_provider_id".into(), json!(p.authentication_provider_id));
    m.insert("declared_user_type".into(), json!(p.declared_user_type));
    m.insert("unique_ids".into(), json!({}));
    m.insert("unique_id_normalized".into(), json!(p.unique_id_normalized));
    json!({ "pseudonym": Value::Object(m) })
}

fn last_login_html(when: &dyn Fn(Option<NaiveDateTime>) -> String, p: &cdb::LoginPseudonymRow) -> String {
    format!(
        "<ul class=\"login_details_list\">\n<li class='login_details'>\n<span class=\"login_details_label\">Last request:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Current login:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Current login IP:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Last login:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Last login IP:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n</ul>\n<a href=\"#\" class=\"login_details_link\">more...</a>\n",
        esc(&when(p.last_request_at)),
        esc(&when(p.current_login_at)),
        esc(p.current_login_ip.as_deref().unwrap_or("none")),
        esc(&when(p.last_login_at)),
        esc(p.last_login_ip.as_deref().unwrap_or("none")),
    )
}

/// `users/_logins` for Canvas-authenticated logins in the domain root account.
#[allow(clippy::too_many_arguments)]
fn logins_fieldset(
    zone: &CalTz,
    when: &dyn Fn(Option<NaiveDateTime>) -> String,
    base: &str,
    target: i64,
    logins: &[cdb::LoginPseudonymRow],
    update: bool,
    manage_sis: bool,
    read_sis: bool,
    can_add: bool,
    root_name: &str,
    passwordable: bool,
    canvas_auth: bool,
) -> String {
    let mut o = String::from(
        "<fieldset\nid=\"login_information\"\nclass=\"responsive\"\n>\n<legend>\n<h4 class=\"profileHeader\">\nLogin Information\n</h4>\n</legend>\n<table class=\"ic-Table\">\n",
    );
    let rows = logins.len() + 1;
    for p in logins {
        o.push_str(&format!(
            "<tr class=\"login\" >\n<td class=\"sso-icon\" data-pseudonym-id=\"{}\">\n</td>\n<th class='overview' scope='row'>\n<b class='unique_id'>{}</b>\n",
            p.id,
            esc(&p.unique_id)
        ));
        if (p.sis_user_id.is_some() && read_sis) || manage_sis {
            o.push_str(&format!(
                "<div>\nSIS ID: <span id=\"sis_user_id_{id}\" class=\"sis_user_id\">{}</span>\n</div>\n<div style=\"display:none\" class=\"can_edit_sis_user_id\">{manage_sis}</div>\n",
                esc(p.sis_user_id.as_deref().unwrap_or("")),
                id = p.id,
            ));
        }
        if (p.integration_id.is_some() && read_sis) || manage_sis {
            o.push_str(&format!(
                "<div>\nIntegration ID: <span id=\"integration_id_{id}\" class=\"integration_id\">{}</span>\n</div>\n",
                esc(p.integration_id.as_deref().unwrap_or("")),
                id = p.id,
            ));
        }
        o.push_str(&format!(
            "</th>\n<td class='account'>\n<a class=\"account_name\" href=\"{base}/accounts/{}\">{}</a>\n</td>\n<td class='details'>\n{}</td>\n",
            p.account_id,
            esc(p.account_name.as_deref().unwrap_or(root_name)),
            if rows > 2 { last_login_html(when, p) } else { String::new() },
        ));
        if update {
            let delete = if p.sis_user_id.is_some() { manage_sis } else { update };
            o.push_str(&format!(
                "<td class='links {pw} {da}'>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/{id}\" class=\"edit_pseudonym_link\" data-account-id=\"{aid}\"><i class=\"icon-edit standalone-icon\"></i></a>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/{id}\" class=\"delete_pseudonym_link\" style=\"{hide}\"><i class=\"icon-end standalone-icon\"></i></a>\n<div id=\"edit_pseudonym_mount_point\"></div>\n</td>\n",
                id = p.id,
                aid = p.account_id,
                hide = if rows <= 2 || !delete { "display: none;" } else { "" },
                pw = if passwordable { "passwordable" } else { "" },
                da = if canvas_auth { "" } else { "delegated-auth" },
            ));
        } else {
            o.push_str("<td>&nbsp;</td>\n");
        }
        o.push_str("</tr>\n");
    }
    o.push_str(&format!(
        "<tr class=\"login blank\" style=\"display: none\">\n<td class=\"sso-icon\" >\n</td>\n<th class='overview' scope='row'>\n<b class='unique_id'></b>\n</th>\n<td class='account'>\n<a class=\"account_name\" href=\"{base}/accounts/%7B%7B%20account_id%20%7D%7D\">&nbsp;</a>\n</td>\n<td class='details'>\n</td>\n<td class='links  '>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/%7B%7B%20id%20%7D%7D\" class=\"edit_pseudonym_link\" data-account-id=\"\"><i class=\"icon-edit standalone-icon\"></i></a>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/%7B%7B%20id%20%7D%7D\" class=\"delete_pseudonym_link\" style=\"{}\"><i class=\"icon-end standalone-icon\"></i></a>\n<div id=\"edit_pseudonym_mount_point\"></div>\n</td>\n</tr>\n",
        if rows <= 2 { "display: none;" } else { "" },
    ));
    if can_add {
        o.push_str(&format!(
            "<tr class=\"add_holder\">\n<td colspan=\"5\">\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms\" data-can-manage-sis=\"{manage_sis}\"  class=\"add_pseudonym_link\">Add Login</a>\n<div id=\"add_pseudonym_mount_point\"></div>\n</td>\n</tr>\n"
        ));
    }
    let mut details: Vec<Value> = logins.iter().map(|p| login_json(zone, p)).collect();
    details.push(Value::Null);
    o.push_str(&format!(
        "</table>\n<div class='inst-extension-login-information' data-extension-details=\"{}\"></div>\n</fieldset>\n",
        esc(&as_json(&Value::Array(details)))
    ));
    o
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
    pool: &canvas_db::PgPool,
    pronouns_allowed: bool,
    zone: &CalTz,
    can_masquerade: bool,
    splittable: bool,
    reported: bool,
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
    if pairing {
        right.push_str("<div id=\"pairing-code\"></div>\n");
    }
    right.push_str(&format!(
        "</div>\n<a href=\"/about/{me}\" class=\"profile_url\" style=\"display: none;\">&nbsp;</a>\n<h2>Registered Web Services</h2>\n<div>\n"
    ));
    right.push_str(&format!(
        "<p>\n{} hasn&#39;t linked any external services to their account yet.\n</p>\n",
        esc(&short_name)
    ));
    if me == target {
        right.push_str(&format!(
            "<p>\nYou haven&#39;t linked your user profile to any external services. You can link your Canvas account to services like X.com. This will make it easier for fellow course and group members to link up with you outside of class.\n</p>\n<p>\n<a href=\"/about/{me}#registered_web_services\" class=\"btn btn-primary\"><i class=\"icon-link\"></i> Link web services to my account</a>\n</p>\n"
        ));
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
            (avatar_url(req, shell, user)?, short_name.clone())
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
    if rights.read_profile {
        content.push_str("<h2>Recent Messages</h2>\nNo Messages\n");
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
    pool: &canvas_db::PgPool,
    pronouns_allowed: bool,
    zone: &CalTz,
    avatar: Option<&str>,
    own_profile: &mut Option<Option<Map<String, Value>>>,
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
    if read_grades && membership.kind == "StudentEnrollment" {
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

    // ---- `@messages`: with profiles, only under the site admin flag
    if rights.read_profile {
        let fenv = FlagEnv {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        let sa = canvas_flags::Target::account(&fenv, shell.site_admin).await?;
        if fenv.feature_enabled(&sa, "show_recent_messages_on_new_roster_user_page").await? {
            content.push_str("<div class=\"more_user_information\">\n<fieldset>\n<legend>\n<h4 class=\"profileHeader\">\nRecent Messages\n</h4>\n</legend>\nNo Messages\n</fieldset>\n</div>\n");
        }
    }
    Ok((right, content))
}
