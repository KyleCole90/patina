//! `PUT /profile/update_profile` (`profile#update_profile`): the profile
//! page's JSON save of the short name, pronouns, title, bio and links.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::users_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::json;

use super::{Outcome, Perm};
use crate::AppState;
use crate::api::{self, Call, Fallback, Param};

pub async fn update_profile(State(app): State<AppState>, req: Request) -> Response {
    let json_format = crate::routes::inbox::wants_json(&req);
    let post = req.method() == axum::http::Method::POST;
    let xhr = req.headers().get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"XMLHttpRequest"));
    api::serve_json(app, req, move |call| async move {
        if post && !call.params.get("_method").is_some_and(|m| m.eq_ignore_ascii_case("put")) {
            return Err(Fallback("POST /profile/update_profile without _method=put"));
        }
        update(call, json_format, xhr).await
    })
    .await
}

/// `params[key]` when it is a plain string.
fn text<'a>(call: &'a Call, key: &str) -> Option<&'a str> {
    call.params.value(key).and_then(Param::text)
}

async fn update(call: Call, json_format: bool, xhr: bool) -> Outcome {
    if !json_format {
        return Err(Fallback("profile#update_profile HTML"));
    }
    if call.ctx.login.is_none() {
        return crate::routes::files::web_refuse(&call, true, "profile#update_profile logged out");
    }
    let me = super::require_session_user(&call).await?;
    let pool = call.ctx.app.db.default_pool();
    let user = db::find_user(pool, me).await?.ok_or(Fallback("profile#update_profile user"))?;
    // `require_registered_user`
    if user.workflow_state != "registered" {
        return Ok(call.error(api::ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "unauthorized", "message": "You need to confirm your email address before you can view this page" }),
        )));
    }
    // `reject_student_view_student`
    if Settings::parse(user.preferences.as_deref()).truthy("fake_student") {
        return Err(Fallback("profile#update_profile student view user"));
    }
    if call.params.has("user_services") || text(&call, "link_urls").is_some() || call.params.value("link_urls").is_some() {
        return Err(Fallback("profile#update_profile links or user services"));
    }

    let root_id = call.ctx.domain_root_account.id;
    let root_settings =
        Settings::parse(canvas_db::accounts::layout(pool, root_id).await?.and_then(|a| a.settings).as_deref());
    let pseudonyms = db::list_active_pseudonyms_for_settings(pool, me).await?;
    let edit = super::profile_settings::details_editable(&pseudonyms, user.avatar_state.as_deref());

    // pronouns: `allowed_to_change_pronouns?`, then a value from the account's list or ""
    let mut pronouns = user.pronouns.clone();
    if let Some(p) = call.params.value("pronouns") {
        let Some(given) = p.text() else {
            return Err(Fallback("profile#update_profile non-text pronouns"));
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
        if let Some(sn) = h.get("short_name") {
            let sn = sn.text().ok_or(Fallback("profile#update_profile non-text short_name"))?;
            if edit.name {
                short_name = Some(sn.to_string());
            }
        }
    }
    if short_name.as_deref() == Some("") {
        short_name = None;
    }

    let existing = db::find_user_profile(pool, me).await?;
    let mut title = existing.as_ref().and_then(|p| p.title.clone());
    let mut bio = existing.as_ref().and_then(|p| p.bio.clone());
    let pronunciation = existing.as_ref().and_then(|p| p.pronunciation.clone());
    if let Some(Param::Hash(h)) = call.params.value("user_profile") {
        if edit.profile {
            if let Some(v) = h.get("title") {
                let v = v.text().ok_or(Fallback("profile#update_profile non-text title"))?;
                if edit.title {
                    title = Some(v.to_string());
                }
            }
            if let Some(v) = h.get("bio") {
                let v = v.text().ok_or(Fallback("profile#update_profile non-text bio"))?;
                if edit.bio {
                    bio = Some(v.to_string());
                }
            }
            if h.contains_key("pronunciation") && root_settings.truthy("enable_name_pronunciation") {
                return Err(Fallback("profile#update_profile name pronunciation"));
            }
        }
    }
    let delete_links = call.params.get("delete_links").is_some_and(|v| !v.is_empty());
    if delete_links && edit.links && canvas_db::fuc_tail3_rows::user_profile_has_links(pool, me).await? {
        return Err(Fallback("profile#update_profile delete_links"));
    }
    // `@user.valid? && @profile.valid?`
    if short_name.as_deref().is_some_and(|s| s.chars().count() > 255)
        || title.as_deref().is_some_and(|s| s.chars().count() > 255)
        || bio.as_deref().is_some_and(|s| s.chars().count() > 65_535)
    {
        return Err(Fallback("profile#update_profile validation"));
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
    let profile_changed = existing.as_ref().is_none_or(|p| p.title != title || p.bio != bio);
    if profile_changed {
        db::upsert_user_profile(pool, me, title.as_deref(), bio.as_deref(), pronunciation.as_deref()).await?;
    }

    let res = super::profile_api::user_profile_action(call, me.to_string(), "includes")
        .await
        .map_err(crate::api::Fallback::after_write)?;
    // `cache_buster`, an `after_action`
    Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
}
