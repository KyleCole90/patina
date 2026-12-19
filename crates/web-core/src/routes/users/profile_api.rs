//! The part of `routes::users::profile_api` other areas use; the rest is in
//! rust/crates/web-users/src/routes/users/profile_api.rs.

use canvas_db::users_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::avatar::{avatar_location, gravatar_url};
use canvas_serializers::user::{name_parts, sortable_name};
use canvas_serializers::{Need, Rows, View};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::{Perm, opt_time};
use crate::api;
use crate::api::{Call, Fallback};

/// Viewer's effective locale (`infer_locale`) for JSON user/profile answers.
pub async fn effective_locale(call: &Call) -> Result<String, Fallback> {
    crate::api::locale::infer(&call.ctx, crate::api::locale::Context::None).await
}

// ============================================================================
// Rich `user_json` builder for Account context (`api_show`, `api_index`, `api_update`, `user_for_merge`)
// ============================================================================

pub struct ExtraUserData {
    pub last_login: Option<NaiveDateTime>,
    pub confirmation_url: Option<String>,
    pub can_update_name: bool,
    pub can_update_avatar: bool,
    pub limit_parent_app_web_access: bool,
    pub time_zone_name: String,
    pub uuid: Option<String>,
    pub account_uuid: Option<String>,
    pub avatar_state: Option<String>,
    pub can_manage_user_details: bool,
    pub can_read_email_in_context: bool,
    /// Whether an associated root account has `file_association_access`,
    /// which `avatar_location` reads for attachment/external avatars
    /// ([`avatar_file_assoc`]).
    pub avatar_file_assoc: bool,
    pub viewer_locale: String,
}

pub fn has(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

/// `Account#service_enabled?(service)` (`app/models/account.rb:2502-2550` + `lib/account_services.rb`).
pub fn service_enabled(allowed_services: Option<&str>, name: &str) -> bool {
    let mut enabled = matches!(name, "google_drive" | "google_docs_previews" | "diigo");
    let Some(raw) = allowed_services.filter(|s| !s.is_empty()) else {
        return enabled;
    };
    let entries: Vec<&str> = raw.split(',').collect();
    if entries.is_empty() {
        return enabled;
    }
    if !entries[0].starts_with('+') && !entries[0].starts_with('-') {
        enabled = false;
    }
    for entry in entries {
        if let Some(rest) = entry.strip_prefix('-') {
            if rest == name {
                enabled = false;
            }
        } else {
            let rest = entry.strip_prefix('+').unwrap_or(entry);
            if rest == name {
                enabled = true;
            }
        }
    }
    enabled
}

pub fn build_user_json_full(
    view: &View<'_>,
    user_id: i64,
    context_account_id: i64,
    includes: &[String],
    extra: &ExtraUserData,
) -> Map<String, Value> {
    // Base fields via `user_json_in_account` (without includes) — guarantees exact parity on
    // id, name, created_at, sortable_name, short_name, sis_user_id, integration_id,
    // sis_import_id, login_id, pronouns, merged_into_user_id.
    let mut json = view.user_json_in_account_bare(user_id, context_account_id, &[]);
    let u = view.user(user_id);
    if json.contains_key("pronouns") {
        let can_add = view.rows.accounts[&view.domain_root].settings.truthy("can_add_pronouns");
        let translated = u
            .pronouns
            .as_deref()
            .filter(|_| can_add)
            .map(|p| crate::i18n::pronouns(&extra.viewer_locale, p));
        json.insert("pronouns".into(), json!(translated));
    }

    // Check `user.account.service_enabled?(:avatars)`
    let user_account = view
        .rows
        .pseudonyms
        .get(&u.id)
        .and_then(|l| l.iter().find(|p| p.workflow_state != "deleted"))
        .map_or(view.p.facts.default_account.0, |p| p.account_id);
    let user_avatars_on = service_enabled(
        view.rows
            .accounts
            .get(&user_account)
            .and_then(|a| a.row.allowed_services.as_deref()),
        "avatars",
    );

    if user_avatars_on {
        if has(includes, "avatar_url") {
            let av = resolve_avatar_url(view, u, extra.avatar_file_assoc);
            json.insert("avatar_url".into(), av.map_or(Value::Null, Value::String));
        }
        if has(includes, "avatar_state") && extra.can_manage_user_details {
            json.insert(
                "avatar_state".into(),
                // `User#avatar_state` reads anything unknown (or nil) as :none
                Value::String(
                    extra
                        .avatar_state
                        .clone()
                        .filter(|s| ["none", "submitted", "approved", "locked", "reported", "re_reported"].contains(&s.as_str()))
                        .unwrap_or_else(|| "none".into()),
                ),
            );
        }
    }

    if has(includes, "last_name") || has(includes, "first_name") {
        let sn = sortable_name(u);
        let (given, surname, _) = name_parts(Some(&sn), true);
        if has(includes, "last_name") {
            json.insert("last_name".into(), Value::String(surname.unwrap_or_default()));
        }
        if has(includes, "first_name") {
            json.insert("first_name".into(), Value::String(given.unwrap_or_default()));
        }
    }

    if has(includes, "email") && extra.can_read_email_in_context {
        json.insert(
            "email".into(),
            view.rows
                .emails
                .get(&u.id)
                .cloned()
                .map_or(Value::Null, Value::String),
        );
    }

    let root_settings = &view.rows.accounts[&view.domain_root].settings;
    if root_settings.truthy("enable_profiles") {
        let prof = view.rows.profiles.get(&u.id);
        if has(includes, "bio") {
            json.insert("bio".into(), prof.and_then(|p| p.bio.clone()).map_or(Value::Null, Value::String));
        }
        if has(includes, "title") {
            json.insert("title".into(), prof.and_then(|p| p.title.clone()).map_or(Value::Null, Value::String));
        }
        if has(includes, "pronunciation") && root_settings.truthy("enable_name_pronunciation") {
            json.insert(
                "pronunciation".into(),
                prof.and_then(|p| p.pronunciation.clone()).map_or(Value::Null, Value::String),
            );
        }
    }

    if has(includes, "locale") {
        let loc = u.locale.as_deref().filter(|l| crate::api::locale::available(l));
        json.insert("locale".into(), loc.map_or(Value::Null, |l| Value::String(l.to_string())));
    }
    if has(includes, "effective_locale") && view.viewer == Some(u.id) {
        json.insert("effective_locale".into(), Value::String(extra.viewer_locale.clone()));
    }
    if has(includes, "confirmation_url") {
        if let Some(url) = &extra.confirmation_url {
            json.insert("confirmation_url".into(), Value::String(url.clone()));
        }
    }
    if has(includes, "last_login") {
        json.insert("last_login".into(), opt_time(extra.last_login));
    }
    if has(includes, "permissions") {
        json.insert(
            "permissions".into(),
            json!({
                "can_update_name": extra.can_update_name,
                "can_update_avatar": extra.can_update_avatar,
                "limit_parent_app_web_access": extra.limit_parent_app_web_access,
            }),
        );
    }
    if has(includes, "terms_of_use") {
        let prefs = Settings::parse(u.preferences.as_deref());
        json.insert("terms_of_use".into(), Value::Bool(prefs.truthy("accepted_terms")));
    }
    if has(includes, "time_zone") {
        json.insert("time_zone".into(), Value::String(extra.time_zone_name.clone()));
    }
    if has(includes, "uuid") {
        json.insert("uuid".into(), extra.uuid.clone().map_or(Value::Null, Value::String));
        json.insert(
            "account_uuid".into(),
            extra.account_uuid.clone().map_or(Value::Null, Value::String),
        );
    }
    json
}

pub fn resolve_avatar_url(
    view: &View<'_>,
    u: &canvas_db::serializer_rows::User,
    file_assoc: bool,
) -> Option<String> {
    let fallback = format!("{}/images/messages/avatar-50.png", view.origin);
    let root = &view.rows.accounts[&view.domain_root];
    if !service_enabled(root.row.allowed_services.as_deref(), "avatars") {
        return Some(fallback);
    }
    let setting = root.settings.str("avatars").unwrap_or("enabled");
    if setting == "disabled" {
        return Some(fallback);
    }
    let source = u.avatar_image_source.as_deref();
    let approved = u.avatar_state.as_deref() == Some("approved");
    let mut url = None;
    if setting == "enabled" || (setting == "enabled_pending" && approved) || setting == "sis_only" {
        if let Some(image) = &u.avatar_image_url {
            url = Some(match source {
                Some("attachment" | "external") if file_assoc => {
                    avatar_location(u.id, image).unwrap_or_else(|| image.clone())
                }
                _ => image.clone(),
            });
        }
    }
    if url.is_none() && setting == "enabled" && source == Some("gravatar") {
        let email = view.rows.emails.get(&u.id).map(String::as_str);
        return Some(gravatar_url(email, 50, None, view.origin));
    }
    let url = url.unwrap_or(fallback);
    if url.starts_with("http://") || url.starts_with("https://") || url.is_empty() {
        Some(url)
    } else {
        Some(format!("{}{url}", view.origin))
    }
}

/// `user.time_zone || @domain_root_account.try(:default_time_zone) || Time.zone`,
/// then `.name` (`user_json`'s `time_zone`).
pub fn user_zone_name(user_tz: Option<&str>, root_tz: Option<&str>) -> String {
    user_tz
        .and_then(crate::time_parse::rails_zone_name)
        .or_else(|| crate::time_parse::account_zone_name(root_tz))
        .unwrap_or_else(|| "UTC".to_string())
}

pub async fn load_extra_user_data(
    call: &Call,
    perm: &mut Perm<'_>,
    rows: &Rows,
    me: i64,
    user: &db::UserRow,
    context_account_id: i64,
    includes: &[String],
) -> Result<ExtraUserData, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let root_id = call.ctx.domain_root_account.id;
    let uid = user.id;

    let (can_manage_user_details, can_read_email, can_update_name, limit_parent) = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(uid)];
            let manage = p.grants(u, Some(UserId(me)), "manage_user_details");
            let read_email = p.grants(p.account(AccountId(context_account_id)), Some(UserId(me)), "read_email_addresses");
            let active_accs: Vec<AccountId> = p
                .pseudonyms_of(UserId(uid))
                .filter(|ps| ps.active)
                .map(|ps| ps.account)
                .collect();
            let edit_name = active_accs.is_empty()
                || active_accs
                    .iter()
                    .any(|&a| p.account(a).settings.not_false("users_can_edit_name"));
            let limit_p = active_accs
                .iter()
                .any(|&a| p.account(a).settings.truthy("limit_parent_app_web_access"));
            (manage, read_email, edit_name, limit_p)
        })
        .await?;

    let root_avatars_on = service_enabled(
        rows.accounts
            .get(&root_id)
            .and_then(|a| a.row.allowed_services.as_deref()),
        "avatars",
    );
    let can_update_avatar = root_avatars_on && user.avatar_state.as_deref() != Some("locked");

    let last_login = if has(includes, "last_login") {
        db::user_last_login_for_account(pool, uid, root_id).await?
    } else {
        None
    };

    let confirmation_url = if has(includes, "confirmation_url") {
        // `CommunicationChannelPresenter#confirmation_url`: the first email
        // channel's code on `HostUrl.context_host` (`.present?` drops "")
        match db::user_first_email_channel(pool, uid).await? {
            Some((_, _, Some(c))) => {
                let host = crate::routes::modules::default_host(&call.ctx).unwrap_or_default();
                Some(format!("{}://{host}/register/{c}", crate::routes::context_pages::protocol(call.ctx.app.test_mode)))
            }
            _ => None,
        }
    } else {
        None
    };

    let root_tz = db::account_tz_and_settings(pool, root_id)
        .await?
        .and_then(|(tz, _)| tz);
    let time_zone_name = user_zone_name(user.time_zone.as_deref(), root_tz.as_deref());

    let account_uuid = if has(includes, "uuid") {
        db::account_uuid(pool, root_id).await?
    } else {
        None
    };

    Ok(ExtraUserData {
        last_login,
        confirmation_url,
        can_update_name,
        can_update_avatar,
        limit_parent_app_web_access: limit_parent,
        time_zone_name,
        uuid: user.uuid.clone(),
        account_uuid,
        avatar_state: user.avatar_state.clone(),
        can_manage_user_details,
        can_read_email_in_context: can_read_email,
        avatar_file_assoc: avatar_file_assoc(call, rows, uid, includes).await?,
        viewer_locale: effective_locale(call).await?,
    })
}

/// `user_json` for a user id; `None` for a missing user.
pub async fn user_json_value_by_id(
    call: &Call,
    me: i64,
    uid: i64,
    context_account_id: i64,
    includes: &[String],
) -> Result<Option<Value>, Fallback> {
    // `set_locale` runs (and may save the user) before the action reads it
    effective_locale(call).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, uid).await? else {
        return Ok(None);
    };
    let root_id = call.ctx.domain_root_account.id;
    let need = Need {
        users: vec![uid],
        viewer: Some(me),
        ..Need::default()
    };
    let rows = Rows::load(pool, &need, root_id).await?;
    let mut pscope = rows.policy_scope(Some(me), root_id);
    pscope.accounts.push(AccountId(context_account_id));
    let mut perm = Perm::load(call, &pscope).await?;
    let extra = load_extra_user_data(call, &mut perm, &rows, me, &user, context_account_id, includes).await?;
    let origin = call.origin.as_str();
    let json = perm
        .ask(|p| {
            let view = View {
                p,
                rows: &rows,
                viewer: Some(me),
                domain_root: root_id,
                origin,
            };
            build_user_json_full(&view, uid, context_account_id, includes, &extra)
        })
        .await?;
    Ok(Some(Value::Object(json)))
}

// ============================================================================
// GET /api/v1/users/:user_id/profile (`profile#settings` JSON)
// ============================================================================

/// Profile contexts have no preferred root, so `SisPseudonym.for` picks from
/// `user.all_active_pseudonyms`: `pseudonyms.shard(user)`, which reads only
/// the default (login) shard in OSS. Resolve ties only when there is more
/// than one live login there.
pub async fn profile_login<'a>(
    pool: &canvas_db::PgPool,
    rows: &'a Rows,
    user: i64,
    locale: &str,
) -> Result<Option<&'a canvas_db::serializer_rows::Pseudonym>, Fallback> {
    let Some(list) = rows.pseudonyms.get(&user) else { return Ok(None) };
    let mut live = list
        .iter()
        .filter(|ps| ps.workflow_state != "deleted" && (0..canvas_core::id::IDS_PER_SHARD).contains(&ps.id));
    let first = live.next();
    if live.next().is_none() {
        return Ok(first);
    }
    let id = db::profile_login_id(pool, user, api::locale::collation(locale)).await?;
    Ok(list.iter().find(|p| Some(p.id) == id))
}

/// `Account#user_list_search_mode_for`: `:preferred` for open registration
/// or a viewer with `manage_user_logins` on the root account, else `:closed`.
pub async fn user_list_v1_preferred(call: &Call, root_id: i64, me: i64) -> Result<bool, Fallback> {
    Ok(user_list_search_mode(call, root_id, me, false).await? == super::user_list_v1::Mode::Preferred)
}

/// `Course#user_list_search_mode_for` (`course`) or the account's:
/// `open_registration?` (the setting, with a Canvas login provider) gives
/// `:open` in a course (`:preferred` when the first active provider is a
/// delegated one) and `:preferred` in an account.
pub async fn user_list_search_mode(
    call: &Call,
    root_id: i64,
    me: i64,
    course: bool,
) -> Result<super::user_list_v1::Mode, Fallback> {
    use super::user_list_v1::Mode;
    let pool = call.ctx.app.db.default_pool();
    let root = canvas_db::accounts_rows::find_account(pool, root_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let providers = canvas_db::misc_rows::active_auth_providers(pool, root_id).await?;
    let types: Vec<&str> = providers.iter().map(|p| p.auth_type.as_deref().unwrap_or("")).collect();
    let open = Settings::parse(root.settings.as_deref()).truthy("open_registration") && types.contains(&"canvas");
    if open {
        // `AuthenticationProvider::Delegated`: everything but canvas and ldap
        let delegated = types.first().is_some_and(|t| *t != "canvas" && *t != "ldap");
        return Ok(if !course || delegated { Mode::Preferred } else { Mode::Open });
    }
    let scope = GroupScope { users: vec![UserId(me)], accounts: vec![AccountId(root_id)], ..GroupScope::default() };
    let mut perm = Perm::load(call, &scope).await?;
    let preferred = perm.ask(|p| p.grants(p.account(AccountId(root_id)), Some(UserId(me)), "manage_user_logins")).await?;
    Ok(if preferred { Mode::Preferred } else { Mode::Closed })
}

/// `SecureRandom.uuid`.
pub fn random_uuid_v4() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("OS randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// `CanvasSlug.generate_securish_uuid`: 40 random alphanumerics.
pub fn securish_uuid() -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut buf = [0u8; 40];
    getrandom::fill(&mut buf).expect("OS randomness");
    buf.iter().map(|&b| ALPHABET[(b as usize) % ALPHABET.len()] as char).collect()
}

/// [`file_association_access_any`] for a user whose `avatar_url` include
/// reads it (`avatar_location`, for an attachment or external avatar).
pub async fn avatar_file_assoc(call: &Call, rows: &Rows, uid: i64, includes: &[String]) -> Result<bool, Fallback> {
    let reads = has(includes, "avatar_url")
        && rows.users.get(&uid).is_some_and(|u| {
            u.avatar_image_url.is_some() && matches!(u.avatar_image_source.as_deref(), Some("attachment" | "external"))
        });
    if reads { file_association_access_any(call, uid).await } else { Ok(false) }
}

/// `user.associated_root_accounts.any? { |a| a.feature_enabled?(:file_association_access) }`.
pub async fn file_association_access_any(call: &Call, user_id: i64) -> Result<bool, Fallback> {
    file_association_access_any_ctx(&call.ctx, user_id).await
}

pub async fn file_association_access_any_ctx(ctx: &crate::ctx::Ctx, user_id: i64) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    let roots = db::user_associated_active_root_account_ids(pool, user_id).await?;
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let env = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    for root in roots {
        let target = canvas_flags::Target::account(&env, root).await?;
        if env.feature_enabled(&target, "file_association_access").await? {
            return Ok(true);
        }
    }
    Ok(false)
}
