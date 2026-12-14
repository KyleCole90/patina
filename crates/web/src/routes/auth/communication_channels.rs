//! `CommunicationChannelsController` (`app/controllers/communication_channels_controller.rb`,
//! `lib/api/v1/communication_channel.rb`):
//! - `GET    /api/v1/users/:user_id/communication_channels` (`index`)
//! - `POST   /api/v1/users/:user_id/communication_channels` (`create`, API)
//! - `POST   /communication_channels` (`create`, web JSON)
//! - `DELETE /api/v1/users/:user_id/communication_channels/:id` (`destroy`)
//! - `DELETE /api/v1/users/:user_id/communication_channels/:type/:address` (`destroy`)
//! - `GET    /confirmations/:user_id/limit_reached(/:id)` (`confirmation_limit_reached`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::auth_rows::{self as db, AuthCommChannelRow};
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page, Param};
use crate::routes::auth::crypto::random_hex;
use crate::routes::auth::{
    Outcome, account_setting_bool, eval_policy, fmt_time, fmt_time_opt, parse_local_id,
    resolve_user_id, strip_json_ext,
};

pub(super) const MAX_CCS_PER_USER: i64 = 100;

pub async fn index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| index_action(call, user_id)).await
}

pub async fn create_api(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return crate::proxy::forward_parts(&app, parts, axum::body::Body::empty(), "body too large").await;
    };
    let raw = (parts.clone(), bytes.clone());
    let req = Request::from_parts(parts, axum::body::Body::from(bytes));
    api::serve_json(app, req, move |call| create_action(call, Some(user_id), Some(raw))).await
}

pub async fn create_web(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, move |call| create_action(call, None, None)).await
}

pub async fn destroy_by_id(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| destroy_id_action(call, user_id, id)).await
}

pub async fn destroy_by_type_address(
    State(app): State<AppState>,
    Path((user_id, path_type, address)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        destroy_type_address_action(call, user_id, path_type, address)
    })
    .await
}

pub async fn limit_reached_no_id(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        confirmation_limit_reached_action(call, user_id, None)
    })
    .await
}

pub async fn limit_reached_with_id(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| {
        confirmation_limit_reached_action(call, user_id, Some(id))
    })
    .await
}

pub(super) async fn reject_fake_student(call: &Call) -> Result<i64, Result<Response, Fallback>> {
    let Some(login) = &call.ctx.login else {
        return Err(Ok(call.error(ApiError::Unauthenticated)));
    };
    let pool = call.ctx.app.db.default_pool();
    let is_fake = db::user_is_fake_student(pool, login.user.id)
        .await
        .map_err(|e| Err(crate::api::raised::db_err(e)))?;
    if is_fake {
        // `reject_student_view_student`: `render_unauthorized_action` with its message
        if !call.ctx.api {
            return Err(Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
                reject_student_view: true,
                ..crate::page::error_pages::ErrorAt::default()
            })));
        }
        return Err(Ok(crate::routes::accounts::unauthorized(call)));
    }
    Ok(login.user.id)
}

pub(super) async fn can_read_bounce_details(ctx: &crate::Ctx, actor_id: i64) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    let Some(site_admin) = canvas_db::accounts::special(pool, "site_admin")
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(false);
    };
    eval_policy(ctx, &[actor_id], &[site_admin.id], |p| {
        p.grants(
            p.account(AccountId(site_admin.id)),
            Some(UserId(actor_id)),
            "read_messages",
        )
    })
    .await
}

pub(super) async fn can_manage_user_details(
    ctx: &crate::Ctx,
    target_user_id: i64,
    actor_id: i64,
) -> Result<bool, Fallback> {
    eval_policy(ctx, &[actor_id, target_user_id], &[], |p| {
        p.facts
            .users
            .get(&UserId(target_user_id))
            .is_some_and(|u| p.grants(u, Some(UserId(actor_id)), "manage_user_details"))
    })
    .await
}

pub(super) async fn can_edit_own_comm_channels(
    ctx: &crate::Ctx,
    target_user_id: i64,
    actor_id: i64,
) -> Result<bool, Fallback> {
    if target_user_id != actor_id {
        return Ok(false);
    }
    let pool = ctx.app.db.default_pool();
    let pseudonyms = db::list_pseudonyms_for_user(pool, actor_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let active_account_ids: Vec<i64> = pseudonyms
        .into_iter()
        .filter(|p| p.workflow_state == "active")
        .map(|p| p.account_id)
        .collect();
    if active_account_ids.is_empty() {
        return Ok(true);
    }
    for acct_id in active_account_ids {
        if let Some(acct) = db::find_account(pool, acct_id)
            .await
            .map_err(crate::api::raised::db_err)?
            && account_setting_bool(acct.settings.as_deref(), "users_can_edit_comm_channels", true)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn index_action(call: Call, raw_user_id: String) -> Outcome {
    let actor_id = match reject_fake_student(&call).await {
        Ok(id) => id,
        Err(res) => return res,
    };
    let pool = call.ctx.app.db.default_pool();
    let raw_seg = strip_json_ext(&raw_user_id);
    let Some(target_user_id) = api::find::user_id(pool, call.ctx.domain_root_account.id, Some(actor_id), raw_seg).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if db::find_active_user(pool, target_user_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    };

    let can_read = eval_policy(&call.ctx, &[actor_id, target_user_id], &[], |p| {
        p.facts
            .users
            .get(&UserId(target_user_id))
            .is_some_and(|u| p.grants(u, Some(UserId(actor_id)), "read"))
    })
    .await?;
    if !can_read {
        return Ok(call.error(ApiError::Unauthorized));
    }

    let channels = db::list_unretired_comm_channels(pool, target_user_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    let Some(page) = Page::from_params(&call.params, channels.len()) else {
        return Ok(call.error(ApiError::Status(StatusCode::NOT_FOUND)));
    };
    let show_bounce = can_read_bounce_details(&call.ctx, actor_id).await?;
    let items: Vec<Value> = page
        .slice(&channels)
        .iter()
        .map(|cc| communication_channel_json(cc, show_bounce))
        .collect();
    // The link retains the original SIS identifier, encoded as one segment.
    let raw_seg = crate::routes::pages::json::escape_url_segment(raw_seg);
    let base = format!("{}/api/v1/users/{raw_seg}/communication_channels", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(items)), &link))
}

/// `raw`: the request as sent, for the `ErrorReport` of a push channel.
async fn create_action(
    call: Call,
    raw_user_id: Option<String>,
    raw: Option<(axum::http::request::Parts, axum::body::Bytes)>,
) -> Outcome {
    let actor_id = match reject_fake_student(&call).await {
        Ok(id) => id,
        Err(res) => return res,
    };
    let pool = call.ctx.app.db.default_pool();
    let is_api = raw_user_id.is_some();
    let target_user_id = match &raw_user_id {
        Some(raw) => match resolve_user_id(pool, raw, actor_id).await? {
            Some(id) => id,
            None => return Ok(call.error(ApiError::NotFound)),
        },
        None => actor_id,
    };

    // `params[:communication_channel][:type]` on a missing one raises
    let cc_opt = match call.params.value("communication_channel") {
        Some(Param::Hash(h)) => Some(h),
        None | Some(Param::Null) => None,
        Some(p) => {
            crate::after_write::note_no_context();
            return Err(match p {
                Param::Str(_) | Param::List(_) => Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()),
                Param::Num(n) if !n.contains(['.', 'e', 'E']) => Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()),
                _ => Fallback::no_method_on("[]", p),
            });
        }
    };
    let nil_cc = || {
        // the controller never runs `get_context`
        crate::after_write::note_no_context();
        Fallback::raised("NoMethodError", "undefined method '[]' for nil".into())
    };
    let text = |k: &str| cc_opt.and_then(|h| h.get(k)).and_then(Param::text).unwrap_or("").to_string();
    let path_type = text("type");
    let mut address = text("address");

    let edit_own = can_edit_own_comm_channels(&call.ctx, target_user_id, actor_id).await?;
    let manage_details = can_manage_user_details(&call.ctx, target_user_id, actor_id).await?;
    if !edit_own && !manage_details {
        if cc_opt.is_none() {
            return Err(nil_cc());
        }
        if path_type != "push" {
            return Ok(call.error(ApiError::Unauthorized));
        }
    }

    // Check `user_can_have_more_channels?`
    let root_row = db::find_account(pool, call.ctx.domain_root_account.id)
        .await
        .map_err(crate::api::raised::db_err)?;
    if let Some(max_allowed) = root_row
        .as_ref()
        .and_then(|a| account_setting_i64(a.settings.as_deref(), "max_communication_channels"))
    {
        let current_count = db::count_unretired_comm_channels_for_user(pool, actor_id)
            .await
            .map_err(crate::api::raised::db_err)?;
        if current_count >= max_allowed {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": { "type": "Maximum number of communication channels reached" } }),
            )));
        }
    }

    let Some(cc_param) = cc_opt else {
        return Err(nil_cc());
    };

    // Resolve push credentials now and defer endpoint creation until all
    // fallible channel reads are complete.
    let push = if path_type == "push" {
        let Some(crate::Source::Token(tok)) = call.ctx.login.as_ref().map(|l| &l.source) else {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": { "type": "Push is only supported when using an access token" } }),
            )));
        };
        let dk = db::find_developer_key(pool, tok.developer_key_id)
            .await
            .map_err(crate::api::raised::db_err)?;
        let Some(sns_arn) = dk.and_then(|k| k.sns_arn).filter(|s| !s.is_empty()) else {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "errors": { "type": "SNS is not configured for this developer key" } }),
            )));
        };
        address = "push".into();
        Some((tok, sns_arn))
    } else {
        None
    };

    let mut skip_confirmation = call.params.boolean("skip_confirmation");
    if path_type == "push" {
        skip_confirmation = true;
    } else if skip_confirmation {
        let site_admin_id = canvas_db::accounts::special(pool, "site_admin")
            .await
            .map_err(crate::api::raised::db_err)?
            .map(|a| a.id);
        let mut accts = vec![call.ctx.domain_root_account.id];
        if let Some(sa) = site_admin_id {
            accts.push(sa);
        }
        let can_skip = eval_policy(&call.ctx, &[actor_id], &accts, |p| {
            let root_ok = p.grants(
                p.account(AccountId(call.ctx.domain_root_account.id)),
                Some(UserId(actor_id)),
                "manage_students",
            );
            let sa_ok = site_admin_id.is_some_and(|sa| {
                p.grants(p.account(AccountId(sa)), Some(UserId(actor_id)), "manage_students")
            });
            root_ok || sa_ok
        })
        .await?;
        skip_confirmation = can_skip;
    }

    // Rails validates the unsaved login even when the eventual checkbox
    // value is "0" (a non-nil string). Only a true value persists the flag.
    let check_login = !is_api && path_type != "push"
        && !matches!(call.params.value("build_pseudonym"), None | Some(Param::Null | Param::Bool(false)));
    let build_pseudonym = check_login && call.params.boolean("build_pseudonym");
    if check_login {
        let id = super::crypto::normalize_unique_id(&address)?;
        if db::exists_pseudonym_unique_id(pool, call.ctx.domain_root_account.id, &id, None, false, None).await? {
            return Ok(super::pseudonyms::model_errors(&call, vec![("unique_id", super::pseudonyms::TAKEN.into(), Some("taken"))]));
        }
        let errors = super::pseudonyms::unique_id_errors(&address);
        if !errors.is_empty() {
            return Ok(super::pseudonyms::model_errors(&call, errors));
        }
    }

    // Check existing channel for (user, path, type)
    let existing = db::find_comm_channel_by_path_type(pool, target_user_id, &address, &path_type, false)
        .await
        .map_err(crate::api::raised::db_err)?;

    if let Some(ref cc) = existing
        && cc.workflow_state != "retired"
        && path_type != "push"
    {
        return Ok(super::pseudonyms::model_errors(&call, vec![("path", "unique!".into(), None)]));
    }

    // Presence, under_user_cc_limit and validate_email run in this order,
    // before the before_save callback maps unknown path types to "email".
    let mut errors = Vec::new();
    for (attr, value) in [("path", &address), ("path_type", &path_type)] {
        if value.trim().is_empty() {
            errors.push((attr, "can't be blank".to_string(), Some("blank")));
        }
    }
    if existing.is_none() && db::count_comm_channels_for_user(pool, target_user_id).await? > MAX_CCS_PER_USER {
        errors.push(("user_id", "user communication_channels limit exceeded".into(), None));
    }
    if existing.is_none() && matches!(path_type.as_str(), "email" | "personal_email") {
        match crate::routes::users::email_address_valid(&address) {
            false => errors.push(("email", "is invalid".into(), Some("invalid"))),
            true => {
                let domain = address.rsplit_once('@').expect("validated email").1.to_ascii_lowercase();
                for root in db::user_associated_root_account_ids(pool, target_user_id).await? {
                    let Some(raw) = db::find_account(pool, root).await?.and_then(|a| a.settings) else { continue };
                    let settings = api::raised::yaml(&raw)?;
                    let banned = match settings.get("banned_email_domains") {
                        Some(Yaml::Array(values)) => values.iter().any(|v| matches!(v, Yaml::Str(s) if *s == domain)),
                        Some(Yaml::Str(s)) => s.contains(&domain),
                        _ => false,
                    };
                    if banned {
                        let locale = api::locale::infer(&call.ctx, api::locale::Context::None).await?;
                        let msg = format!(
                            "Translation missing. Options considered were:\n\
                             - {locale}.activerecord.errors.models.communication_channel.attributes.email.forbidden\n\
                             - {locale}.activerecord.errors.models.communication_channel.forbidden\n\
                             - {locale}.activerecord.errors.messages.forbidden\n\
                             - {locale}.errors.attributes.email.forbidden\n\
                             - {locale}.errors.messages.forbidden"
                        );
                        errors.push(("email", msg, Some("forbidden")));
                        break;
                    }
                }
            }
        }
    }
    // `set_root_account_ids`: the user's own `root_account_ids` column
    let root_account_ids = canvas_db::feature_flag_writes::user_root_account_ids(pool, target_user_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    // `push_endpoint` may have saved an endpoint before the channel saves
    let pushed = push.is_some();
    if let Some((tok, sns_arn)) = push
        && let Some(res) = push_endpoint(&call, tok, &sns_arn, cc_param.get("token").and_then(Param::text), raw).await?
    {
        return Ok(res);
    }
    if !errors.is_empty() {
        return Ok(super::pseudonyms::model_errors(&call, errors));
    }
    let path_type = match path_type.as_str() {
        "email" | "sms" | "twitter" | "push" | "slack" | "personal_email" => path_type.as_str(),
        _ => "email",
    };

    let workflow_state = if skip_confirmation {
        "active"
    } else {
        "unconfirmed"
    };
    let now = call.ctx.clock.now_naive();
    let conf_code = random_hex(20);
    // `consider_building_pseudonym` (before_save): an active channel saves its
    // login first and clears the flag
    let login = match build_pseudonym && workflow_state == "active" {
        true => Some(
            super::pseudonyms::ChannelLogin::build(pool, target_user_id, &address)
                .await
                .map_err(|e| if pushed { Fallback::after_write(e) } else { e })?,
        ),
        false => None,
    };
    let mut gained = false;
    if let Some(login) = &login {
        db::insert_pseudonym(pool, &login.new_pseudonym(now)).await.map_err(Fallback::after_write)?;
        if !db::find_user(pool, target_user_id)
            .await
            .map_err(Fallback::after_write)?
            .is_some_and(|u| matches!(u.workflow_state.as_str(), "creation_pending" | "deleted"))
        {
            gained = db::ensure_user_account_association(pool, login.account_id(), target_user_id, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }
    let build_pseudonym = build_pseudonym && login.is_none();

    let saved = match existing {
        // an active push channel saves with nothing changed: no write
        Some(cc) if cc.workflow_state == "active" && path_type == "push"
            && cc.root_account_ids.as_deref().unwrap_or_default() == root_account_ids.as_slice() => cc,
        Some(cc) => db::update_comm_channel_reactivate(
            pool,
            cc.id,
            &address,
            workflow_state,
            if cc.confirmation_code.is_none() {
                Some(conf_code.as_str())
            } else {
                None
            },
            build_pseudonym,
            &root_account_ids,
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?,
        None => db::insert_comm_channel(
            pool,
            target_user_id,
            &address,
            path_type,
            workflow_state,
            &conf_code,
            build_pseudonym,
            &root_account_ids,
            now,
        )
        .await
        .map_err(crate::api::Fallback::after_write)?,
    };

    if skip_confirmation {
        // `@user.register if skip_confirmation`
        if let Some(u) = db::find_user(pool, target_user_id)
            .await
            .map_err(crate::api::Fallback::after_write)?
            && u.workflow_state != "registered"
        {
            let _ = db::register_user_and_set_tz(pool, target_user_id, Some("registered"), None, now).await;
        }
    } else if saved.confirmation_sent_count <= 2 && saved.bounce_count.unwrap_or(0) == 0 {
        let _ = db::increment_cc_confirmation_sent_count(pool, saved.id, now).await;
    }

    crate::routes::users::sync_new_roots(&call, target_user_id, usize::from(gained))
        .await
        .map_err(Fallback::after_write)?;
    let show_bounce = can_read_bounce_details(&call.ctx, actor_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(communication_channel_json(&saved, show_bounce)))
}

/// `CommunicationChannel#destroy` retires the channel. Its after_commit
/// checks a previously bouncing channel even though it is now retired.
pub(super) async fn retire_channel(call: &Call, cc: &AuthCommChannelRow) -> Result<AuthCommChannelRow, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    let retired = db::retire_comm_channel(pool, cc.id, now).await.map_err(Fallback::after_write)?;
    db::touch_user(pool, cc.user_id, now).await.map_err(Fallback::after_write)?;
    if cc.bounce_count.unwrap_or(0) >= 1 && cc.workflow_state != "retired" {
        update_bouncing_message(call, &retired).await.map_err(Fallback::after_write)?;
    }
    Ok(retired)
}

/// `User#update_bouncing_channel_message!`: a non-SIS bounce overrides a
/// dismissal. Otherwise only the remaining unretired, non-SIS channels count.
pub(super) async fn update_bouncing_message(call: &Call, cc: &AuthCommChannelRow) -> Result<(), Fallback> {
    use crate::routes::users::{decode_prefs_hash, pref_hash_get, pref_hash_set, yaml_truthy};

    let pool = call.ctx.app.db.default_pool();
    let user = db::find_user(pool, cc.user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let key = "show_bouncing_channel_message";
    let previous = pref_hash_get(&prefs, key);
    let force = cc.bounce_count.unwrap_or(0) >= 1 && !db::comm_channel_is_imported(pool, cc.id).await?;
    let mut show = force;
    if !force {
        for other in db::list_unretired_comm_channels(pool, cc.user_id).await? {
            if other.bounce_count.unwrap_or(0) >= 1 && !db::comm_channel_is_imported(pool, other.id).await? {
                show = !matches!(previous, Some(Yaml::Bool(false)));
                break;
            }
        }
    }
    if show != yaml_truthy(previous) {
        pref_hash_set(&mut prefs, key, Yaml::Bool(show));
        let raw = canvas_core::yaml::encode(&Yaml::Hash(prefs));
        canvas_db::users_rows::update_user_preferences(pool, cc.user_id, &raw, call.ctx.clock.now_naive()).await?;
    }
    Ok(())
}

async fn destroy_id_action(call: Call, raw_user_id: String, raw_id: String) -> Outcome {
    let actor_id = match reject_fake_student(&call).await {
        Ok(id) => id,
        Err(res) => return res,
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(target_user_id) = resolve_user_id(pool, &raw_user_id, actor_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(cc_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(cc) = db::find_comm_channel_by_id_for_user(pool, target_user_id, cc_id, true)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    finish_destroy(&call, actor_id, target_user_id, cc).await
}

async fn destroy_type_address_action(
    call: Call,
    raw_user_id: String,
    path_type: String,
    address: String,
) -> Outcome {
    let actor_id = match reject_fake_student(&call).await {
        Ok(id) => id,
        Err(res) => return res,
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(target_user_id) = resolve_user_id(pool, &raw_user_id, actor_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let clean_address = strip_json_ext(&address);
    let Some(cc) = db::find_comm_channel_by_path_type(pool, target_user_id, clean_address, &path_type, true)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    finish_destroy(&call, actor_id, target_user_id, cc).await
}

async fn finish_destroy(
    call: &Call,
    actor_id: i64,
    target_user_id: i64,
    cc: AuthCommChannelRow,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let manage_details = can_manage_user_details(&call.ctx, target_user_id, actor_id).await?;
    let allowed = if manage_details {
        true
    } else if can_edit_own_comm_channels(&call.ctx, target_user_id, actor_id).await? {
        let imported = db::comm_channel_is_imported(pool, cc.id)
            .await
            .map_err(crate::api::raised::db_err)?;
        if !imported {
            true
        } else {
            let root = db::find_account(pool, call.ctx.domain_root_account.id)
                .await
                .map_err(crate::api::raised::db_err)?;
            account_setting_bool(
                root.as_ref().and_then(|a| a.settings.as_deref()),
                "edit_institution_email",
                true,
            )
        }
    } else {
        false
    };
    if !allowed {
        return Ok(call.error(ApiError::Unauthorized));
    }

    // `validate :not_otp_communication_channel`
    if cc.path_type == "sms"
        && let Some(u) = db::find_user(pool, target_user_id)
            .await
            .map_err(crate::api::raised::db_err)?
        && u.otp_communication_channel_id == Some(cc.id)
    {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "workflow_state": ["Can't remove a user's SMS that is used for one time passwords"] }),
        )));
    }

    let retired = retire_channel(&call, &cc).await?;

    let show_bounce = can_read_bounce_details(&call.ctx, actor_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    Ok(call.json(communication_channel_json(&retired, show_bounce)))
}

async fn confirmation_limit_reached_action(
    call: Call,
    raw_user_id: String,
    raw_id: Option<String>,
) -> Outcome {
    let actor_id = match reject_fake_student(&call).await {
        Ok(id) => id,
        Err(res) => return res,
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(target_user_id) = parse_local_id(&raw_user_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(_) = db::find_user(pool, target_user_id)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    let allowed = eval_policy(&call.ctx, &[actor_id, target_user_id], &[], |p| {
        p.facts.users.get(&UserId(target_user_id)).is_some_and(|u| {
            p.grants(u, Some(UserId(actor_id)), "manage")
                || p.grants(u, Some(UserId(actor_id)), "manage_user_details")
        })
    })
    .await?;
    if !allowed {
        return Ok(call.error(ApiError::Unauthorized));
    }
    let Some(raw_id) = raw_id.filter(|s| !s.is_empty()) else {
        return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({}))));
    };
    let Some(cc_id) = parse_local_id(&raw_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let Some(cc) = db::find_comm_channel_by_id_for_user(pool, target_user_id, cc_id, false)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    Ok(call.json(json!({
        "confirmation_limit_reached": cc.confirmation_sent_count > 2
    })))
}

/// `Api::V1::CommunicationChannel#communication_channel_json`.
pub fn communication_channel_json(cc: &AuthCommChannelRow, read_bounce_details: bool) -> Value {
    let eff_type = if cc.path_type == "personal_email" {
        "email"
    } else {
        cc.path_type.as_str()
    };
    let address = if eff_type == "push" {
        "For All Devices"
    } else {
        cc.path.as_str()
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(cc.id));
    m.insert("position".into(), json!(cc.position));
    m.insert("workflow_state".into(), json!(cc.workflow_state));
    m.insert("user_id".into(), json!(cc.user_id));
    m.insert("created_at".into(), json!(fmt_time(cc.created_at)));
    if read_bounce_details {
        m.insert("bounce_count".into(), json!(cc.bounce_count));
        m.insert("last_bounce_at".into(), fmt_time_opt(cc.last_bounce_at));
        m.insert(
            "last_transient_bounce_at".into(),
            fmt_time_opt(cc.last_transient_bounce_at),
        );
        m.insert(
            "last_suppression_bounce_at".into(),
            fmt_time_opt(cc.last_suppression_bounce_at),
        );
        m.insert(
            "last_bounce_summary".into(),
            extract_bounce_summary(cc.last_bounce_details.as_deref()),
        );
        m.insert(
            "last_transient_bounce_summary".into(),
            extract_bounce_summary(cc.last_transient_bounce_details.as_deref()),
        );
    }
    m.insert("address".into(), json!(address));
    m.insert("type".into(), json!(eff_type));
    Value::Object(m)
}

pub(super) fn extract_bounce_summary(raw_yaml: Option<&str>) -> Value {
    let Some(raw) = raw_yaml else {
        return Value::Null;
    };
    let entries = match yaml::decode(raw) {
        Ok(Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e)) => e,
        _ => return Value::Null,
    };
    for (k, v) in entries {
        if matches!(&k, Yaml::Str(s) | Yaml::Symbol(s) if s == "bouncedRecipients")
            && let Yaml::Array(items) = v
            && let Some(Yaml::Hash(first) | Yaml::HashWithIndifferentAccess(first)) = items.first()
        {
            for (fk, fv) in first {
                if matches!(&fk, Yaml::Str(s) | Yaml::Symbol(s) if s == "diagnosticCode")
                    && let Yaml::Str(code) = fv
                {
                    return Value::String(code.clone());
                }
            }
        }
    }
    Value::Null
}

fn account_setting_i64(settings_yaml: Option<&str>, key: &str) -> Option<i64> {
    let raw = settings_yaml?;
    let entries = match yaml::decode(raw) {
        Ok(Yaml::Hash(e) | Yaml::HashWithIndifferentAccess(e)) => e,
        _ => return None,
    };
    for (k, v) in entries {
        if matches!(&k, Yaml::Symbol(s) | Yaml::Str(s) if s == key) {
            return match v {
                Yaml::Int(n) => Some(n),
                Yaml::Str(s) => s.parse().ok(),
                _ => None,
            };
        }
    }
    None
}

/// The push branch past the `sns_arn` check: `NotificationEndpoint.create!`
/// unless the token already has one. Its `before_create` calls SNS through
/// `DeveloperKey.sns(region:)`; that client is nil without `sns_creds`, so
/// `create_platform_endpoint` raises `NoMethodError` before any row is
/// written: a 500 with its `ErrorReport`. `None` means the endpoint exists
/// and the channel is created next.
async fn push_endpoint(
    call: &Call,
    tok: &canvas_db::access_tokens::AccessToken,
    sns_arn: &str,
    token: Option<&str>,
    raw: Option<(axum::http::request::Parts, axum::body::Bytes)>,
) -> Result<Option<Response>, Fallback> {
    let Some((parts, body)) = raw else {
        return Err(Fallback("SNS push notification endpoint creation"));
    };
    let ct = parts.headers.get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !ct.starts_with("application/x-www-form-urlencoded") {
        return Err(Fallback("SNS push notification endpoint creation"));
    }
    let token = token.unwrap_or("");
    let pool = call.ctx.app.db.default_pool();
    if canvas_db::auth_push::endpoint_exists(pool, tok.id, token).await? {
        return Ok(None);
    }
    if token.is_empty() {
        return Err(Fallback("push channel without a token"));
    }
    let path_params = crate::api::error_report::route_path_parameters(&parts);
    let path_params: Vec<(&str, &str)> = path_params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let meta = format!("at={};dk={};o=communication_channels;n=create;", tok.id, tok.developer_key_id);
    let request_parameters = crate::api::error_report::inspect_form(&body);
    let (class, message) = match super::sns::creds(call.ctx.app.test_mode)? {
        None => ("NoMethodError".to_string(), "undefined method 'create_platform_endpoint' for nil".to_string()),
        Some(creds) => {
            let region = super::sns::arn_region(sns_arn).ok_or(Fallback("SNS ARN without a region"))?;
            let global = crate::routes::speedgrader::common::global_id(pool, tok.id).await?;
            // write-safety: SNS CreatePlatformEndpoint is idempotent for one token
            match super::sns::create_platform_endpoint(&creds, region, sns_arn, token, &global.to_string()).await? {
                super::sns::SnsResult::Arn(arn) => {
                    canvas_db::auth_push::insert_endpoint(pool, tok.id, token, &arn, call.ctx.clock.now_naive())
                        .await
                        .map_err(Fallback::after_write)?;
                    return Ok(None);
                }
                // write-safety-reset: the write above is in the other arm
                // `Canvas::Errors.capture_exception`, then taking over the
                // endpoint with `set_endpoint_attributes`: Rails does that
                super::sns::SnsResult::Error { code, .. } if code == "InvalidParameter" => {
                    return Err(Fallback("SNS endpoint exists with other attributes"));
                }
                super::sns::SnsResult::Error { code, message } => (format!("Aws::SNS::Errors::{code}"), message),
            }
        }
    };
    let path_params = crate::api::error_report::route_path_parameters(&parts);
    let path_params: Vec<(&str, &str)> = path_params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let meta = format!("at={};dk={};o=communication_channels;n=create;", tok.id, tok.developer_key_id);
    let raised = crate::api::error_report::Raised {
        class: &class,
        message: &message,
        response_code: 500,
        meta_headers: &meta,
        path_parameters: &path_params,
        request_parameters: &request_parameters,
        json: true,
    };
    let rcid = crate::api::error_report::request_context_id();
    let id = crate::api::error_report::log(&call.ctx, &parts, &raised, &rcid).await?;
    Ok(Some(call.enc.render(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({
            "errors": [{ "message": "An error occurred.", "error_code": "internal_server_error" }],
            "error_report_id": id,
        }),
    )))
}
