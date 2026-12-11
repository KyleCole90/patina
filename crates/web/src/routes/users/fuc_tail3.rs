//! `PUT /profile/update_profile` (`profile#update_profile`): the profile
//! page's JSON save of the short name, pronouns, title, bio and links.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use canvas_db::users_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use super::{Outcome, Perm, param_to_bool};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};
use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};

pub async fn update_profile(State(app): State<AppState>, req: Request) -> Response {
    let json_format = crate::routes::inbox::wants_json(&req);
    let post = req.method() == axum::http::Method::POST;
    let xhr = req.headers().get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"XMLHttpRequest"));
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| async move {
        if post && !call.params.get("_method").is_some_and(|m| m.eq_ignore_ascii_case("put")) {
            return Err(Fallback::method_override_or_no_route(call.params.get("_method")));
        }
        update(call, headers, json_format, xhr).await
    })
    .await
}

/// `CanvasHttp.validate_url(value, allowed_schemes: %w[http https])` for profile links.
fn validate_profile_link_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4095 {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let lower = with_scheme.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return None;
    }
    if with_scheme.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return None;
    }
    Some(with_scheme)
}

async fn build_flash_success_cookie(
    call: &Call,
    headers: &HeaderMap,
    xhr: bool,
    success: bool,
) -> Result<Option<axum::http::HeaderValue>, Fallback> {
    let key = &call.ctx.app.cookie_key;
    let now_ts = call.ctx.clock.now().timestamp();
    let fresh_session = call.ctx.session_cookie.is_none()
        && call.ctx.login.as_ref().is_some_and(|l| matches!(l.source, crate::auth::Source::Session));
    if xhr && !fresh_session {
        return Ok(None);
    }
    let mut sess = if call.ctx.session_cookie.is_some() {
        SessionHash::from_headers_with_expiry(key, headers, now_ts, call.ctx.session_expire_after)
    } else {
        SessionHash::from_ctx(&call.ctx)
    };
    if fresh_session && let Some(l) = &call.ctx.login {
        let base = crate::session_sync::global_base(call.ctx.app.db.default_pool()).await?;
        let gid = base + l.real.as_ref().map_or(l.user.id, |r| r.user.id);
        sess.set_i64("user_id", gid);
    }
    if !xhr {
        sess.set(
            "flash",
            marshal_hash(vec![
                ("discard", SessionVal::Array(Vec::new())),
                ("flashes", marshal_hash(vec![("success", SessionVal::Bool(success))])),
            ]),
        );
    }
    Ok(Some(sess.to_set_cookie(key, now_ts)))
}

async fn update(call: Call, headers: HeaderMap, json_format: bool, xhr: bool) -> Outcome {
    if call.ctx.login.is_none() {
        return crate::routes::files::web_refuse(&call, json_format, "profile#update_profile logged out");
    }
    let me = super::require_session_user(&call).await?;
    let pool = call.ctx.app.db.default_pool();
    let user = db::find_user(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
    // `require_registered_user`
    if user.workflow_state != "registered" {
        return super::registration_incomplete(&call, json_format, xhr);
    }
    // `reject_student_view_student`
    if Settings::parse(user.preferences.as_deref()).truthy("fake_student") {
        return crate::routes::modules::web_unauthorized(&call, json_format);
    }

    let root_id = call.ctx.domain_root_account.id;
    let root_settings =
        Settings::parse(canvas_db::accounts::layout(pool, root_id).await?.and_then(|a| a.settings).as_deref());
    let pseudonyms = db::list_active_pseudonyms_for_settings(pool, me).await?;
    let edit = super::profile_settings::details_editable(&pseudonyms, user.avatar_state.as_deref());

    // pronouns: `allowed_to_change_pronouns?`, then a value from the account's list or ""
    let mut pronouns = user.pronouns.clone();
    if let Some(p) = call.params.value("pronouns")
        && !matches!(p, Param::Null)
    {
        let given = match p.text() {
            Some(s) => s,
            None => return Err(Fallback::no_method_on("strip", p)),
        };
        let allowed = if root_settings.not_false("can_change_pronouns") {
            true
        } else if root_settings.truthy("can_add_pronouns") {
            let root = AccountId(root_id);
            let scope = GroupScope { users: vec![UserId(me)], accounts: vec![root], ..GroupScope::default() };
            let mut perm = Perm::load(&call, &scope).await?;
            perm.ask(|p| p.grants(p.account(root), Some(UserId(me)), "manage_courses_admin")).await?
        } else {
            false
        };
        let locale = super::profile_api::effective_locale(&call).await?;
        let valid = given.is_empty()
            || super::profile_update::account_pronouns(&root_settings, &locale).iter().any(|a| a == given.trim());
        if allowed && valid {
            // `User#pronouns=` untranslates; blank is nil
            pronouns = (!given.trim().is_empty()).then(|| super::profile_update::untranslate_pronoun(given, &locale));
        }
    }

    let mut short_name = user.short_name.clone();
    if let Some(Param::Hash(h)) = call.params.value("user") {
        if let Some(sn) = h.get("short_name").and_then(Param::text)
            && edit.name
        {
            short_name = Some(sn.to_string());
        }
    }
    if short_name.as_deref() == Some("") {
        short_name = None;
    }

    let existing = db::find_user_profile(pool, me).await?;
    let mut title = existing.as_ref().and_then(|p| p.title.clone());
    let mut bio = existing.as_ref().and_then(|p| p.bio.clone());
    let mut pronunciation = existing.as_ref().and_then(|p| p.pronunciation.clone());
    if let Some(Param::Hash(h)) = call.params.value("user_profile") {
        if edit.profile {
            if let Some(v) = h.get("title").and_then(Param::text)
                && edit.title
            {
                title = Some(v.to_string());
            }
            if let Some(v) = h.get("bio").and_then(Param::text)
                && edit.bio
            {
                bio = Some(v.to_string());
            }
            if let Some(v) = h.get("pronunciation").and_then(Param::text)
                && root_settings.truthy("enable_name_pronunciation")
            {
                let (role_types, is_admin) =
                    canvas_db::fuc_tail3_rows::user_pronunciation_roles(pool, me, root_id).await?;
                let can_pron = (root_settings.truthy("allow_name_pronunciation_edit_for_students")
                    && role_types.iter().any(|t| t == "StudentEnrollment"))
                    || (root_settings.truthy("allow_name_pronunciation_edit_for_teachers")
                        && role_types.iter().any(|t| {
                            matches!(t.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment")
                        }))
                    || (root_settings.truthy("allow_name_pronunciation_edit_for_admins") && is_admin);
                if can_pron {
                    pronunciation = Some(v.to_string());
                }
            }
        }
    }

    // Links to update (prepared before any writes)
    let new_links: Option<Vec<(String, String)>> = if edit.links
        && let (Some(urls_p), Some(titles_p)) = (call.params.value("link_urls"), call.params.value("link_titles"))
        && !matches!(urls_p, Param::Null)
        && !matches!(titles_p, Param::Null)
    {
        let urls: Vec<String> = match urls_p {
            Param::List(items) => items.iter().map(|p| p.text().unwrap_or("").to_string()).collect(),
            other => return Err(Fallback::no_method_on("zip", other)),
        };
        let titles: Vec<String> = match titles_p {
            Param::List(items) => items.iter().map(|p| p.text().unwrap_or("").to_string()).collect(),
            _ => Vec::new(),
        };
        let mut valid_links = Vec::new();
        for (i, u) in urls.into_iter().enumerate() {
            let t = titles.get(i).cloned().unwrap_or_default();
            if u.trim().is_empty() && t.trim().is_empty() {
                continue;
            }
            if t.chars().count() > 255 {
                continue;
            }
            if let Some(valid_u) = validate_profile_link_url(&u) {
                valid_links.push((valid_u, t));
            }
        }
        Some(valid_links)
    } else if call.params.get("delete_links").is_some_and(|v| !v.is_empty()) {
        Some(Vec::new())
    } else {
        None
    };

    // `user_services` visibility partition (prepared before any writes)
    let user_service_updates: Option<(Vec<String>, Vec<String>)> = match call.params.value("user_services") {
        Some(Param::Hash(h)) => {
            let mut vis = Vec::new();
            let mut invis = Vec::new();
            for (svc, val) in h {
                if param_to_bool(val) {
                    vis.push(svc.clone());
                } else {
                    invis.push(svc.clone());
                }
            }
            Some((vis, invis))
        }
        _ => None,
    };

    // `@user.valid? && @profile.valid?`
    let mut profile_errors = Map::new();
    let max_err = |attr: &str, max: usize| {
        json!([{
            "attribute": attr,
            "message": format!("{max} characters is the maximum allowed"),
            "type": "too_long",
        }])
    };
    if title.as_deref().is_some_and(|s| s.chars().count() > 255) {
        profile_errors.insert("title".into(), max_err("title", 255));
    }
    if bio.as_deref().is_some_and(|s| s.chars().count() > 65_535) {
        profile_errors.insert("bio".into(), max_err("bio", 65_535));
    }
    if pronunciation.as_deref().is_some_and(|s| s.chars().count() > 255) {
        profile_errors.insert("pronunciation".into(), max_err("pronunciation", 255));
    }
    let user_invalid = short_name.as_deref().is_some_and(|s| s.chars().count() > 255);
    let profile_url = format!("{}/about/{me}", call.origin);
    if user_invalid || !profile_errors.is_empty() {
        let mut res = if json_format {
            call.error(api::ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": Value::Object(profile_errors) }),
            ))
        } else {
            crate::redirect::found(&profile_url)
        };
        res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
        if let Some(c) = build_flash_success_cookie(&call, &headers, xhr, false).await? {
            res.headers_mut().append(header::SET_COOKIE, c);
        }
        return Ok(res);
    }

    // `@user.save!`: changed attributes (a NULL `preferences` saves as `{}`)
    let now = call.ctx.clock.now_naive();
    let prefs_changed = user.preferences.is_none();
    let mut stuck: std::collections::BTreeSet<String> =
        user.stuck_sis_fields.as_deref().unwrap_or("").split(',').filter(|f| !f.is_empty()).map(str::to_string).collect();
    let before = stuck.clone();
    if short_name != user.short_name {
        stuck.insert("short_name".into());
    }
    if pronouns != user.pronouns {
        stuck.insert("pronouns".into());
    }
    if short_name != user.short_name || pronouns != user.pronouns || prefs_changed || stuck != before {
        let stuck_col = (stuck != before).then(|| stuck.iter().cloned().collect::<Vec<_>>().join(","));
        canvas_db::fuc_tail3_rows::save_user_profile_fields(
            pool,
            me,
            short_name.as_deref(),
            pronouns.as_deref(),
            stuck_col.as_deref(),
            now,
        )
        .await?;
    }
    // `@profile.save!`: a new profile is inserted, a changed one updated
    let profile_changed = existing.as_ref().is_none_or(|p| {
        p.title != title || p.bio != bio || p.pronunciation != pronunciation
    });
    if profile_changed || new_links.is_some() {
        db::upsert_user_profile(pool, me, title.as_deref(), bio.as_deref(), pronunciation.as_deref())
            .await
            .map_err(Fallback::after_write)?;
    }
    if let Some(links) = new_links {
        canvas_db::fuc_tail3_rows::replace_user_profile_links(pool, me, &links, now)
            .await
            .map_err(Fallback::after_write)?;
    }
    if let Some((vis, invis)) = user_service_updates {
        canvas_db::fuc_tail3_rows::update_user_services_visibility(pool, me, &vis, true)
            .await
            .map_err(Fallback::after_write)?;
        canvas_db::fuc_tail3_rows::update_user_services_visibility(pool, me, &invis, false)
            .await
            .map_err(Fallback::after_write)?;
    }

    let cookie_hdr = build_flash_success_cookie(&call, &headers, xhr, true)
        .await
        .map_err(Fallback::after_write)?;
    let mut res = if json_format {
        super::profile_api::user_profile_action(call, me.to_string(), "includes")
            .await
            .map_err(crate::api::Fallback::after_write)?
    } else {
        crate::redirect::found(&profile_url)
    };
    res = crate::routes::auth::login_redirect::cache_buster(xhr, res);
    if let Some(c) = cookie_hdr {
        res.headers_mut().append(header::SET_COOKIE, c);
    }
    Ok(res)
}
