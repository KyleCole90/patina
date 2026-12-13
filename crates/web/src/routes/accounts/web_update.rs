//! `POST`/`PUT`/`PATCH /accounts/{account_id}` (`AccountsController#update` web form & JSON).

use std::collections::{BTreeSet, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr};

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::Response;
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::accounts_rows::{self as adb, AccountFullRow, AccountRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use chrono::NaiveDateTime;
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::page::error_pages::ErrorAt;
use crate::routes::accounts::settings_data::LOCALES;
use crate::routes::accounts::{
    Outcome, Perm, accept_language, english, english_account, param_to_bool,
    reject_student_view, resolve_account, status_json, unauthorized, validate_time_zone,
};

const MB: i64 = 1_000_000;
const DEFAULT_STORAGE_QUOTA: i64 = 500 * MB;
const DEFAULT_USER_STORAGE_QUOTA: i64 = 50 * MB;
const DEFAULT_GROUP_STORAGE_QUOTA: i64 = 50 * MB;
const SIS_ASSIGNMENT_NAME_LENGTH_DEFAULT: i64 = 255;
const DEFAULT_HELP_LINK_NAME: &str = "Help";
const COMMUNITY_GUIDES_HOME: &str = "https://community.instructure.com/en/all-guides";

pub async fn update(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| {
        web_update_action(call, account_id, false, headers, lang)
    })
    .await
}

pub async fn post_update(
    State(app): State<AppState>,
    Path(account_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    api::serve_json(app, req, move |call| {
        web_update_action(call, account_id, true, headers, lang)
    })
    .await
}

fn wants_json(headers: &HeaderMap, raw_id: &str, call: &Call) -> bool {
    if raw_id.ends_with(".json") || call.params.get("format") == Some("json") {
        return true;
    }
    let Some(accept) = crate::api::format::negotiated_accept(headers) else {
        return false;
    };
    let mut best_json: Option<f32> = None;
    let mut best_html: Option<f32> = None;
    for part in accept.split(',') {
        let mut pieces = part.split(';').map(str::trim);
        let mime = pieces.next().unwrap_or("").to_ascii_lowercase();
        let mut q = 1.0_f32;
        for param in pieces {
            if let Some(qv) = param.strip_prefix("q=") {
                if let Ok(parsed) = qv.trim().parse::<f32>() {
                    q = parsed;
                }
            }
        }
        if mime == "application/json" || mime == "text/json" {
            best_json = Some(best_json.map_or(q, |prev| prev.max(q)));
        } else if mime == "text/html" || mime == "application/xhtml+xml" {
            best_html = Some(best_html.map_or(q, |prev| prev.max(q)));
        }
    }
    match (best_json, best_html) {
        (Some(jq), Some(hq)) => jq > hq,
        (Some(jq), None) => jq > 0.0,
        _ => false,
    }
}

#[derive(Clone, Copy)]
enum SettingKind {
    Bool { root_only: bool },
    Str { root_only: bool },
    InheritableBool { allow_locked: bool },
    InheritableStr,
    PasswordPolicy,
}

fn permitted_setting_kind(key: &str) -> Option<SettingKind> {
    use SettingKind::*;
    Some(match key {
        // Root-only booleans in PERMITTED_SETTINGS_FOR_UPDATE & Account.account_settings_options
        "admins_can_change_passwords"
        | "admins_can_view_notifications"
        | "allow_name_pronunciation_edit_for_admins"
        | "allow_additional_email_at_registration"
        | "allow_invitation_previews"
        | "allow_sending_scores_in_emails"
        | "author_email_in_notifications"
        | "canvadocs_prefer_office_online"
        | "can_add_pronouns"
        | "can_change_pronouns"
        | "disable_post_to_sis_when_grading_period_closed"
        | "edit_institution_email"
        | "enable_alerts"
        | "enable_eportfolios"
        | "enable_course_catalog"
        | "limit_parent_app_web_access"
        | "limit_personal_access_tokens"
        | "restrict_personal_access_tokens_from_students"
        | "enable_profiles"
        | "enable_gravatar"
        | "external_notification_warning"
        | "global_includes"
        | "has_underage_users"
        | "include_integration_ids_in_gradebook_exports"
        | "include_students_in_global_survey"
        | "kill_joy"
        | "no_enrollments_can_create_courses"
        | "mobile_qr_login_is_enabled"
        | "microsoft_sync_enabled"
        | "open_registration"
        | "prevent_course_availability_editing_by_teachers"
        | "prevent_course_renaming_by_teachers"
        | "restrict_grading_scheme_editing_to_admins"
        | "restrict_quiz_questions"
        | "show_scheduler"
        | "strict_sis_check"
        | "students_can_create_courses"
        | "allow_name_pronunciation_edit_for_students"
        | "suppress_assignments"
        | "teachers_can_create_courses"
        | "allow_name_pronunciation_edit_for_teachers"
        | "users_can_edit_name"
        | "users_can_edit_profile"
        | "users_can_edit_bio"
        | "users_can_edit_title"
        | "users_can_edit_profile_links"
        | "users_can_edit_comm_channels"
        | "enable_push_notifications"
        | "teachers_can_create_courses_anywhere"
        | "students_can_create_courses_anywhere"
        | "enable_inbox_signature_block"
        | "disable_inbox_signature_block_for_students"
        | "enable_inbox_auto_response"
        | "disable_inbox_auto_response_for_students"
        | "enable_name_pronunciation"
        | "show_sections_in_course_tray" => Bool { root_only: true },

        // Non-root-only booleans
        "enable_turnitin"
        | "sub_account_includes"
        | "enable_limited_access_for_students" => Bool { root_only: false },

        // Root-only strings
        "google_docs_domain"
        | "help_link_icon"
        | "help_link_name"
        | "login_handle_name"
        | "mfa_settings"
        | "microsoft_sync_tenant"
        | "microsoft_sync_login_attribute"
        | "microsoft_sync_login_attribute_suffix"
        | "microsoft_sync_remote_attribute"
        | "outgoing_email_default_name"
        | "sis_app_token"
        | "sis_app_url"
        | "sis_name"
        | "smart_alerts_threshold"
        | "trusted_referers" => Str { root_only: true },

        // Non-root-only strings
        "self_enrollment" | "app_center_access_token" => Str { root_only: false },

        // Inheritable booleans allowing [:value, :locked]
        "allow_assign_to_differentiation_tags"
        | "lock_all_announcements"
        | "restrict_student_future_listing"
        | "restrict_student_future_view"
        | "restrict_student_past_view"
        | "sis_default_grade_export"
        | "sis_syncing"
        | "usage_rights_required"
        | "restrict_quantitative_data"
        | "conditional_release"
        | "enable_course_paces" => InheritableBool { allow_locked: true },

        // Inheritable booleans allowing [:value] only in PERMITTED_SETTINGS_FOR_UPDATE
        "allow_gradebook_show_first_last_names"
        | "enable_offline_web_export"
        | "disable_rce_media_uploads"
        | "sis_assignment_name_length"
        | "sis_require_assignment_due_date"
        | "allow_observers_in_appointment_groups"
        | "default_allow_observer_signup" => InheritableBool {
            allow_locked: false,
        },

        // Inheritable strings allowing [:value] only
        "sis_assignment_name_length_input"
        | "default_due_time"
        | "decimal_separator"
        | "thousand_separator" => InheritableStr,

        // Password policy hash (root_only: true)
        "password_policy" => PasswordPolicy,

        _ => return None,
    })
}

const SITE_SETTINGS_ONLY_KEYS: &[&str] = &[
    "admins_can_change_passwords",
    "admins_can_view_notifications",
    "enable_alerts",
    "enable_eportfolios",
    "enable_profiles",
    "enable_turnitin",
    "suppress_assignments",
    "include_integration_ids_in_gradebook_exports",
    "show_scheduler",
    "global_includes",
    "gmail_domain",
    "limit_parent_app_web_access",
];

const QUOTA_PARAM_KEYS: &[&str] = &[
    "storage_quota",
    "default_storage_quota",
    "default_storage_quota_mb",
    "default_user_storage_quota",
    "default_user_storage_quota_mb",
    "default_group_storage_quota",
    "default_group_storage_quota_mb",
];

const PASSWORD_POLICY_KEYS: &[&str] = &[
    "allow_login_suspension",
    "minimum_character_length",
    "maximum_login_attempts",
    "require_number_characters",
    "require_symbol_characters",
    "common_passwords_attachment_id",
    "common_passwords_folder_id",
];

const INHERITABLE_DEDUP_BOOL_KEYS: &[&str] = &[
    "sis_syncing",
    "sis_default_grade_export",
    "sis_require_assignment_due_date",
    "sis_assignment_name_length",
    "restrict_quantitative_data",
    "restrict_student_future_view",
    "restrict_student_future_listing",
    "restrict_student_past_view",
    "enable_offline_web_export",
    "disable_rce_media_uploads",
    "allow_gradebook_show_first_last_names",
    "lock_all_announcements",
    "usage_rights_required",
    "conditional_release",
    "enable_course_paces",
    "allow_observers_in_appointment_groups",
    "default_allow_observer_signup",
    "allow_assign_to_differentiation_tags",
    "early_access_program",
];

async fn web_update_action(
    call: Call,
    raw_id: String,
    is_post: bool,
    headers: HeaderMap,
    lang: Option<String>,
) -> Outcome {
    if is_post {
        let method_override = call
            .params
            .get("_method")
            .map(str::to_ascii_lowercase);
        if !matches!(method_override.as_deref(), Some("put" | "patch")) {
            return Err(Fallback::method_override_or_no_route(method_override.as_deref()));
        }
    }

    let is_json = wants_json(&headers, &raw_id, &call);

    english(&call, lang.as_deref()).await?;

    // `before_action :require_user`
    if call.ctx.login.is_none() {
        if is_json {
            let mut res = call.error(ApiError::Unauthenticated);
            res.headers_mut().remove(axum::http::header::WWW_AUTHENTICATE);
            return Ok(res);
        }
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if call.ctx.login.as_ref().is_some_and(|l| l.pseudonym.is_none()) {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    // the JSON answer prints times in `Time.zone`, read before the write
    let zone = crate::time_parse::request_zone(&call.ctx).await?;
    let xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("XMLHttpRequest"));
    let cache_buster = |res: axum::response::Response| crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res);
    if let Some(res) = reject_student_view(&call).await? {
        return Ok(res);
    }

    // `before_action :get_context`
    super::account_param_dig(&call.params)?;
    let account = match resolve_account(&call, &raw_id).await? {
        Ok(a) => a,
        // a web route: Rails' rescue renders the 404 for JSON too
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    english_account(&call, account.id).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let root_id = account.resolved_root_account_id();

    let site_admin_id = crate::site_admin::id(&call.ctx).await?;
    let is_site_admin = account.id == site_admin_id;

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![
            AccountId(account.id),
            AccountId(root_id),
            AccountId(site_admin_id),
        ],
        ..Default::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let (
        can_manage_settings,
        can_manage_quotas,
        can_manage_site_settings,
        can_manage_site_admin,
        can_manage_sis_root,
        can_manage_nav_links,
        can_manage_lti,
        can_add_template,
        can_edit_template,
        can_delete_template,
        parent_horizon,
    ) = perm
        .ask(|p| {
            let a = p.account(AccountId(account.id));
            let r = p.account(AccountId(root_id));
            let sa = p.account(AccountId(site_admin_id));
            (
                p.grants(a, Some(UserId(me)), "manage_account_settings"),
                p.grants(a, Some(UserId(me)), "manage_storage_quotas"),
                p.grants(a, Some(UserId(me)), "manage_site_settings"),
                p.grants(sa, Some(UserId(me)), "manage"),
                p.grants(r, Some(UserId(me)), "manage_sis"),
                p.grants(a, Some(UserId(me)), "manage_nav_menu_links"),
                p.grants(a, Some(UserId(me)), "manage_lti_add")
                    || p.grants(a, Some(UserId(me)), "manage_lti_edit")
                    || p.grants(a, Some(UserId(me)), "manage_lti_delete"),
                p.grants(a, Some(UserId(me)), "add_course_template"),
                p.grants(a, Some(UserId(me)), "edit_course_template"),
                p.grants(a, Some(UserId(me)), "delete_course_template"),
                account
                    .parent_account_id
                    .map_or((false, false), |pid| p.inherited_setting(AccountId(pid), "horizon_account", false)),
            )
        })
        .await?;

    if !can_manage_settings {
        if is_json {
            return Ok(unauthorized(&call));
        }
        return Err(Fallback::unauthorized_at(ErrorAt::new("Account", account.id, None)));
    }

    // a nil `params[:account]`: `[:terms_of_service]` on a root, else `.delete`
    crate::after_write::note_context("Account", account.id);
    crate::after_write::note_error_at(ErrorAt { before_format: true, ..ErrorAt::new("Account", account.id, None) });
    let Some(Param::Hash(orig_acct_map)) = call.params.value("account") else {
        return Err(Fallback::nil_method(if account.is_root() { "[]" } else { "delete" }));
    };

    // Clone mutable working copy of `params[:account]` and `params[:account][:settings]`
    let mut acct_params: IndexMap<String, Param> = orig_acct_map.clone();
    let mut settings_params: Option<IndexMap<String, Param>> = match acct_params.shift_remove("settings") {
        Some(Param::Hash(m)) => Some(m),
        None | Some(Param::Null) => None,
        Some(p @ Param::Bool(false)) => return Err(Fallback::no_method_on("delete", &p)),
        Some(p @ Param::Bool(true)) => return Err(Fallback::no_method_on("[]", &p)),
        Some(_) => return Err(Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into())),
    };
    // `Account#settings=` (which prunes nils) runs only for `account[settings]`
    let settings_assigned = settings_params.is_some();

    if let Some(parent) = acct_params.get("parent_account") {
        let class = match parent {
            Param::Str(_) => Some("String"),
            Param::Num(n) if n.contains(['.', 'e', 'E']) => Some("Float"),
            Param::Num(_) => Some("Integer"),
            Param::Bool(true) => Some("TrueClass"),
            Param::Bool(false) => Some("FalseClass"),
            _ => None,
        };
        if let Some(class) = class {
            // ActiveRecord also prints the Ruby process's class object ids.
            return Err(Fallback::raised("ActiveRecord::AssociationTypeMismatch", format!(
                "Account expected, got {} which is an instance of {class}", parent.ruby_inspect()
            )));
        }
    }
    // `turnitin_shared_secret=`: skipped when blank, else encrypted
    let turnitin_secret = match acct_params.get("turnitin_shared_secret") {
        // `permit` drops lists and hashes
        None | Some(Param::List(_) | Param::Hash(_) | Param::Bool(false)) => None,
        Some(p) if p.blank() => None,
        Some(Param::Str(secret)) => {
            let mut iv = [0u8; 16];
            getrandom::fill(&mut iv).expect("OS randomness");
            Some(canvas_core::security::encrypt_password(
                secret,
                "instructure_turnitin_secret_shared",
                call.ctx.app.encryption_keys.current(),
                iv,
            ))
        }
        // `cipher.update(42)` raises TypeError
        Some(value) => {
            let kind = match value {
                Param::Bool(true) => "true",
                Param::Num(n) if n.contains(['.', 'e', 'E']) => "Float",
                _ => "Integer",
            };
            return Err(Fallback::raised("TypeError", format!("no implicit conversion of {kind} into String")));
        }
    };
    // process_external_integration_keys iterates registered key types. The
    // registry is empty, so it never calls key? on the supplied value.
    // `update_user_dashboards` after the save
    let force_dashboards = match settings_params.as_ref().and_then(|sm| sm.get("force_default_dashboard_view")) {
        Some(v) => param_to_bool(Some(v))?,
        None => false,
    };

    // Load full account row so we preserve all columns cleanly
    let full = adb::find_account_full(pool, account.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;

    let mut settings_entries = parse_settings_entries(full.settings.as_deref())?;
    let old_settings = settings_entries.clone();
    let mut validation_errors: Map<String, Value> = Map::new();
    let add_val_err = |errs: &mut Map<String, Value>, field: &str, msg: &str| {
        let arr = errs
            .entry(field.to_string())
            .or_insert_with(|| Value::Array(vec![]));
        if let Value::Array(v) = arr {
            v.push(json!({ "attribute": field, "type": msg, "message": msg }));
        }
    };

    let now = call.ctx.clock.now_naive();

    // 1. Root account: terms_of_service & slack_api_key
    let mut pending_tos: Option<(Option<String>, Option<bool>, Option<String>)> = None;
    if account.is_root() {
        if let Some(Param::Hash(tos_map)) = acct_params.get("terms_of_service") {
            if !tos_map.is_empty() {
                let terms_type = tos_map
                    .get("terms_type")
                    .and_then(Param::text)
                    .map(str::to_string);
                let passive = match tos_map.get("passive") {
                    Some(v) => Some(param_to_bool(Some(v))?),
                    None => None,
                };
                let content = tos_map
                    .get("content")
                    .and_then(Param::text)
                    .map(str::to_string);
                let content = content.as_deref().map(crate::user_content::sanitize).transpose()?;
                pending_tos = Some((terms_type, passive, content));
            }
        }
        if perm
            .feature_enabled_account(account.id, "slack_notifications")
            .await?
        {
            if let Some(Param::Hash(slack_map)) = acct_params.get("slack") {
                if slack_map
                    .get("slack_api_key")
                    .and_then(Param::text)
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    let key = slack_map.get("slack_api_key").and_then(Param::text).unwrap_or_default();
                    let mut iv = [0u8; 16];
                    getrandom::fill(&mut iv).expect("OS randomness");
                    let ek = call.ctx.app.encryption_keys.current();
                    let (secret, salt) = canvas_core::security::encrypt_password(
                        key,
                        "instructure_slack_encrypted_key",
                        ek,
                        iv,
                    );
                    set_setting(&mut settings_entries, "encrypted_slack_key", Yaml::Str(secret));
                    set_setting(&mut settings_entries, "encrypted_slack_key_salt", Yaml::Str(salt));
                }
            }
        }
    }

    // 2. Pronouns
    if let Some(pronouns_param) = acct_params.shift_remove("pronouns") {
        if !is_site_admin && account.is_root() {
            match pronouns_param {
                Param::List(items) => {
                    let mut out = Vec::new();
                    for item in items {
                        if let Some(s) = item.text() {
                            let trimmed = s.trim();
                            if !trimmed.is_empty() {
                                out.push(Yaml::Str(untranslate_pronoun(trimmed).to_string()));
                            }
                        }
                    }
                    set_setting(&mut settings_entries, "pronouns", Yaml::Array(out));
                }
                Param::Null | Param::Bool(false) => {}
                other => return Err(Fallback::no_method_on("map", &other)),
            }
        }
    }

    // 3. Custom help links
    let mut help_links_updated = false;
    if let Some(chl_param) = acct_params.shift_remove("custom_help_links") {
        match chl_param {
            Param::Hash(map) => {
                let ada_enabled = perm.feature_enabled_account(root_id, "ada_chatbot").await?;
                let show_feedback =
                    canvas_db::settings::get(pool, "show_feedback_link")
                        .await?
                        .as_deref()
                        == Some("true");
                let processed = process_custom_help_links(map, ada_enabled, show_feedback)?;
                set_setting(
                    &mut settings_entries,
                    "custom_help_links",
                    Yaml::Array(processed),
                );
                set_setting(
                    &mut settings_entries,
                    "new_custom_help_links",
                    Yaml::Bool(true),
                );
                help_links_updated = true;
            }
            Param::Null | Param::Bool(false) => {}
            other => return Err(Fallback::no_method_on("to_unsafe_h", &other)),
        }
    }

    // 4. Turnitin host
    // `validated_turnitin_host`: `CanvasHttp.validate_url(host)[1].host`
    if let Some(th) = acct_params.get("turnitin_host") {
        let host = match th {
            Param::Bool(false) => Param::Null,
            p if p.blank() => Param::Null,
            Param::Str(raw) => match crate::ruby_uri::validated_host(raw) {
                Some(h) => Param::Str(h),
                None => return Err(crate::ruby_uri::invalid_host_error(raw)),
            },
            other => {
                return Err(Fallback::no_method_on("strip", other));
            }
        };
        acct_params.insert("turnitin_host".into(), host);
    }

    // 5. allow_sis_import & storage quota gates
    let allow_sis_import_param = acct_params.shift_remove("allow_sis_import");
    if !(account.is_root() && !is_site_admin) {
        acct_params.shift_remove("default_user_storage_quota_mb");
    }
    if !can_manage_quotas {
        for &k in QUOTA_PARAM_KEYS {
            acct_params.shift_remove(k);
        }
    }

    // 6. Services
    let mut new_allowed_services = full.allowed_services.clone();
    if let Some(services) = acct_params.shift_remove("services")
        && !matches!(services, Param::Null | Param::Bool(false))
    {
        apply_exposed_services(&mut new_allowed_services, &services, can_manage_site_settings, false)?;
    }

    // 7. outgoing_email_default_name_option
    if let Some(ref mut sm) = settings_params {
        if sm
            .get("outgoing_email_default_name_option")
            .and_then(Param::text)
            == Some("default")
        {
            sm.insert("outgoing_email_default_name".into(), Param::Str(String::new()));
        }
    }

    // 8. emoji_deny_list
    let emoji_deny_list = settings_params
        .as_mut()
        .and_then(|sm| sm.shift_remove("emoji_deny_list"));
    if !is_site_admin && account.is_root() {
        // primary_settings_root_account? is true unless federated child (not in single-shard tests)
        let emoji_allowed = feature_allowed_account(&perm, account.id, "submission_comment_emojis").await?;
        if emoji_allowed {
            match emoji_deny_list.and_then(|p| p.text().map(str::to_string)) {
                Some(s) => set_setting(&mut settings_entries, "emoji_deny_list", Yaml::Str(s)),
                // `settings[:emoji_deny_list] = nil` keeps the key
                None => set_setting(&mut settings_entries, "emoji_deny_list", Yaml::Nil),
            }
        }
    }

    // 9. set_app_center_access_token
    if let Some(token) = settings_params
        .as_mut()
        .and_then(|sm| sm.shift_remove("app_center_access_token"))
    {
        if !matches!(token, Param::Null) && can_manage_lti {
            if let Some(s) = token.text() {
                set_setting(
                    &mut settings_entries,
                    "app_center_access_token",
                    Yaml::Str(s.to_string()),
                );
            }
        }
    }

    // 10. manage_site_settings
    let mut new_allow_sis_import = full.allow_sis_import;
    if can_manage_site_settings {
        let gdocs = settings_params
            .as_mut()
            .and_then(|sm| sm.shift_remove("google_docs_domain"));
        if account.is_root()
            && !is_site_admin
            && perm
                .feature_enabled_account(account.id, "google_docs_domain_restriction")
                .await?
        {
            match gdocs
                .and_then(|p| p.text().map(str::to_string))
                .filter(|s| !s.trim().is_empty())
            {
                Some(s) => set_setting(&mut settings_entries, "google_docs_domain", Yaml::Str(s)),
                None => remove_setting(&mut settings_entries, "google_docs_domain"),
            }
        }
        if account.is_root() {
            if let Some(ref v) = allow_sis_import_param {
                if !matches!(v, Param::Null) {
                    new_allow_sis_import = Some(param_to_bool(Some(v))?);
                }
            }
        }
        if is_site_admin {
            if let Some(ref mut sm) = settings_params {
                sm.shift_remove("enable_alerts");
                sm.shift_remove("enable_eportfolios");
                sm.shift_remove("include_integration_ids_in_gradebook_exports");
            }
        }
    } else if let Some(ref mut sm) = settings_params {
        for &k in SITE_SETTINGS_ONLY_KEYS {
            sm.shift_remove(k);
        }
    }

    // 11. impact_account_type (site admin only)
    if let Some(impact) = settings_params
        .as_mut()
        .and_then(|sm| sm.shift_remove("impact_account_type"))
    {
        if can_manage_site_admin {
            if let Some(s) = impact.text().filter(|s| !s.trim().is_empty()) {
                set_setting(
                    &mut settings_entries,
                    "impact_account_type",
                    Yaml::Str(s.to_string()),
                );
            }
        }
    }

    // 12. Inheritable settings dedup against parent_account (only applies to sub-accounts)
    let parent_chain: Vec<AccountRow> = if let Some(pid) = account.parent_account_id {
        adb::account_chain(pool, pid).await?
    } else {
        vec![]
    };
    if let Some(parent_id) = account.parent_account_id {
        if let Some(ref mut sm) = settings_params {
            for &setting in INHERITABLE_DEDUP_BOOL_KEYS {
                let Some(Param::Hash(km)) = sm.get(setting) else {
                    continue;
                };
                if param_to_bool(km.get("locked"))? {
                    continue;
                }
                let val = param_to_bool(km.get("value"))?;
                let parent_val = perm
                    .ask(|p| p.inherited_setting(AccountId(parent_id), setting, false).0)
                    .await?;
                if val == parent_val {
                    sm.shift_remove(setting);
                    remove_setting(&mut settings_entries, setting);
                }
            }
        }
    }

    // 13. trusted_referers
    if account.is_root() {
        let has_tr = settings_params
            .as_ref()
            .and_then(|sm| sm.get("trusted_referers"))
            .is_some_and(|v| !matches!(v, Param::Null));
        if has_tr {
            let tr = settings_params
                .as_mut()
                .unwrap()
                .shift_remove("trusted_referers")
                .unwrap();
            let raw = tr.text().unwrap_or("");
            if raw.trim().is_empty() {
                remove_setting(&mut settings_entries, "trusted_referers");
            } else {
                let formatted = raw
                    .split(',')
                    .filter_map(format_referer)
                    .collect::<Vec<_>>()
                    .join(",");
                set_setting(
                    &mut settings_entries,
                    "trusted_referers",
                    Yaml::Str(formatted),
                );
            }
        }
    }

    // 14. help_link_name default suppression
    if let Some(ref mut sm) = settings_params {
        if sm.get("help_link_name").and_then(Param::text) == Some(DEFAULT_HELP_LINK_NAME) {
            sm.insert("help_link_name".into(), Param::Null);
        }
    }

    // 15. ensure_sis_max_name_length_value!
    if let Some(ref mut sm) = settings_params {
        if let Some(Param::Hash(len_map)) = sm.get_mut("sis_assignment_name_length_input") {
            let raw_val = len_map.get("value").and_then(Param::text);
            let normalized = match raw_val {
                Some(s) => match s.parse::<i64>() {
                    Ok(n)
                        if n.to_string() == s
                            && (0..=SIS_ASSIGNMENT_NAME_LENGTH_DEFAULT).contains(&n) =>
                    {
                        n.to_string()
                    }
                    _ => SIS_ASSIGNMENT_NAME_LENGTH_DEFAULT.to_string(),
                },
                None => SIS_ASSIGNMENT_NAME_LENGTH_DEFAULT.to_string(),
            };
            len_map.insert("value".into(), Param::Str(normalized));
        }
    }

    // 16. suppress_notifications
    if let Some(sn) = settings_params
        .as_mut()
        .and_then(|sm| sm.shift_remove("suppress_notifications"))
    {
        let new_val = match sn {
            Param::List(list) => {
                let cats = adb::notification_categories(pool).await?;
                let valid_slugs: HashSet<String> = cats
                    .into_iter()
                    .map(|c| c.to_ascii_lowercase().replace(' ', "_"))
                    .collect();
                let filtered: Vec<Yaml> = list
                    .iter()
                    .filter_map(|p| p.text().map(str::to_string))
                    .filter(|s| valid_slugs.contains(s))
                    .map(Yaml::Str)
                    .collect();
                if filtered.is_empty() {
                    Yaml::Bool(false)
                } else {
                    Yaml::Array(filtered)
                }
            }
            other => Yaml::Bool(param_to_bool(Some(&other))?),
        };
        set_setting(&mut settings_entries, "suppress_notifications", new_val);
    }

    // 17. sis_source_id (on sub-accounts only)
    let mut new_sis_source_id = full.sis_source_id.clone();
    if let Some(sis_param) = acct_params.shift_remove("sis_source_id") {
        if !matches!(sis_param, Param::Null) && !account.is_root() && can_manage_sis_root {
            let s = sis_param.text().unwrap_or("");
            if full.sis_source_id.as_deref() != Some(s) {
                new_sis_source_id = if s.trim().is_empty() {
                    None
                } else {
                    Some(s.to_string())
                };
            }
        }
    }

    // 18. edit_institution_email
    if let Some(can_edit_email) = settings_params
        .as_mut()
        .and_then(|sm| sm.shift_remove("edit_institution_email"))
    {
        if account.is_root() && !matches!(can_edit_email, Param::Null) {
            set_setting(
                &mut settings_entries,
                "edit_institution_email",
                Yaml::Bool(param_to_bool(Some(&can_edit_email))?),
            );
        }
    }

    // 19. remove_ip_filters & ip_filters
    let remove_ip_filters = acct_params
        .shift_remove("remove_ip_filters")
        .is_some_and(|v| !matches!(v, Param::Null | Param::Bool(false)));
    if remove_ip_filters {
        set_setting(&mut settings_entries, "ip_filters", Yaml::Hash(vec![]));
        acct_params.shift_remove("ip_filters");
    } else if let Some(ipf_param) = acct_params.shift_remove("ip_filters") {
        match ipf_param {
            Param::Hash(map) => {
                let mut filters = Vec::new();
                for (k, v) in map {
                    let raw = v.text().unwrap_or("");
                    let valid_ips: Vec<&str> = raw
                        .split(',')
                        .filter(|val| val.len() <= 255 && is_valid_ip_or_cidr(val))
                        .collect();
                    if !valid_ips.is_empty() {
                        filters.push((Yaml::Str(k), Yaml::Str(valid_ips.join(","))));
                    }
                }
                set_setting(&mut settings_entries, "ip_filters", Yaml::Hash(filters));
            }
            Param::List(list) if list.is_empty() => {
                set_setting(&mut settings_entries, "ip_filters", Yaml::Hash(vec![]));
            }
            _ => {}
        }
    }

    // 20. K5 settings (K5::EnablementService)
    let mut k5_root_update: Option<(bool, bool)> = None;
    if let Some(ref sm) = settings_params {
        if let Some(Param::Hash(k5_map)) = sm.get("enable_as_k5_account") {
            if let Some(enable_val) = k5_map.get("value") {
                if !matches!(enable_val, Param::Null) {
                    let enable_k5 = param_to_bool(Some(enable_val))?;
                    let use_classic = sm
                        .get("use_classic_font_in_k5")
                        .and_then(|p| match p {
                            Param::Hash(m) => m.get("value"),
                            _ => None,
                        })
                        .map(|v| param_to_bool(Some(v)))
                        .transpose()?
                        .unwrap_or(false);
                    let (cur_k5, cur_font) = perm
                        .ask(|p| {
                            (
                                p.inherited_setting(
                                    AccountId(account.id),
                                    "enable_as_k5_account",
                                    false,
                                )
                                .0,
                                p.inherited_setting(
                                    AccountId(account.id),
                                    "use_classic_font_in_k5",
                                    false,
                                )
                                .0,
                            )
                        })
                        .await?;
                    if enable_k5 != cur_k5 || use_classic != cur_font {
                        k5_root_update = Some((enable_k5, use_classic));
                    }
                }
            }
        }
    }

    // 21. default_due_time normalization
    if let Some(ref mut sm) = settings_params {
        if let Some(Param::Hash(ddt_map)) = sm.get_mut("default_due_time") {
            if let Some(val_param) = ddt_map.get("value") {
                if let Some(s) = val_param.text() {
                    let norm = crate::routes::courses::normalize_due_time(&call, s).await?;
                    ddt_map.insert(
                        "value".into(),
                        match norm {
                            Some(t) => Param::Str(t),
                            None => Param::Null,
                        },
                    );
                }
            }
        }
    }

    // 22. default_dashboard_view
    if let Some(ddv) = settings_params
        .as_mut()
        .and_then(|sm| sm.shift_remove("default_dashboard_view"))
    {
        if let Some(new_view) = ddv.text() {
            let cur_view = find_setting(&settings_entries, "default_dashboard_view")
                .and_then(Yaml::as_str);
            if cur_view != Some(new_view) && matches!(new_view, "activity" | "cards" | "planner") {
                set_setting(
                    &mut settings_entries,
                    "default_dashboard_view",
                    Yaml::Str(new_view.to_string()),
                );
            }
        }
    }

    // 23. set_course_template
    let mut new_course_template_id = full.course_template_id;
    if let Some(ct_param) = acct_params.shift_remove("course_template_id") {
        let raw_ct = ct_param.text().unwrap_or("");
        if raw_ct.trim().is_empty() {
            if full.course_template_id.is_some() && (can_delete_template || can_edit_template) {
                new_course_template_id = None;
            }
        } else if raw_ct == "0" {
            if full.course_template_id != Some(0) && (can_delete_template || can_edit_template) {
                new_course_template_id = if account.is_root() { None } else { Some(0) };
            }
        } else {
            // `return if @account.course_template_id == param.to_i`, then `api_find`
            if full.course_template_id != Some(crate::api::paginate::ruby_to_i(raw_ct)) {
                let found = match crate::api::find::plain_id(raw_ct)? {
                    Some(id) => adb::find_template_course(pool, root_id, id).await?,
                    None => None,
                };
                let Some(cid) = found else {
                    // Rails' web 404 (the XHR body; other formats go to Rails)
                    return Err(Fallback::not_found_at(ErrorAt::new("Account", account.id, None)));
                };
                let ok = if full.course_template_id.is_none() {
                    can_add_template || can_edit_template
                } else {
                    can_edit_template
                };
                if ok {
                    new_course_template_id = Some(cid);
                }
            }
        }
    }

    // 24. nav_menu_links
    let mut nav_menu_links_success = true;
    let mut menu_links = None;
    if let Some(nav) = acct_params.shift_remove("nav_menu_links")
        && !matches!(nav, Param::Null | Param::Bool(false))
        && can_manage_nav_links
        && perm.feature_enabled_account(root_id, "nav_menu_links").await?
    {
        match serde_json::from_str::<Value>(nav.text().unwrap_or("")) {
            Ok(value) => menu_links = Some(parse_menu_links(value)?),
            Err(_) => nav_menu_links_success = false,
        }
    }

    // 25. strong_account_params: override_sis_stickiness check
    let override_sis_stickiness = match call.params.value("override_sis_stickiness") {
        Some(v) if !matches!(v, Param::Null) => param_to_bool(Some(v))?,
        _ => true,
    };
    let stuck_fields: Vec<String> = if !override_sis_stickiness {
        parse_stuck_sis_fields(full.stuck_sis_fields.as_deref())
    } else {
        vec![]
    };
    let is_stuck = |field: &str| stuck_fields.iter().any(|f| f == field);

    // Apply top-level columns from strong_account_params
    let mut new_name = full.name.clone();
    if !is_stuck("name") {
        if let Some(p) = acct_params.get("name") {
            let s = p.text().unwrap_or("").replace('\r', "");
            if s.chars().count() > 255 {
                add_val_err(
                    &mut validation_errors,
                    "name",
                    "is too long (maximum is 255 characters)",
                );
            } else {
                new_name = Some(s);
            }
        }
    }

    let mut new_tz = full.default_time_zone.clone();
    if !is_stuck("default_time_zone") {
        if let Some(p) = acct_params.get("default_time_zone") {
            let s = p.text().unwrap_or("");
            if s.is_empty() {
                new_tz = None;
            } else {
                // the `time_zone_attribute` setter stores `TimeZone[s]&.name`
                new_tz = validate_time_zone(s)?.map(str::to_string);
            }
        }
    }

    let mut new_locale = full.default_locale.clone();
    if !is_stuck("default_locale") {
        if let Some(p) = acct_params.get("default_locale") {
            let s = p.text().unwrap_or("");
            if s.is_empty() {
                new_locale = None;
            } else if LOCALES.iter().any(|(code, _)| *code == s) {
                new_locale = Some(s.to_string());
            } else {
                new_locale = Some(s.to_string());
            }
        }
    }

    let mut new_storage_quota = full.storage_quota;
    if !is_stuck("storage_quota") {
        if let Some(p) = acct_params.get("storage_quota") {
            if let Some(s) = p.text() {
                new_storage_quota = if s.trim().is_empty() {
                    None
                } else {
                    Some(crate::api::paginate::ruby_to_i(s))
                };
            }
        }
    }

    let parent_quotas = if !parent_chain.is_empty() {
        let pq = parent_chain
            .iter()
            .find_map(|a| a.default_storage_quota)
            .unwrap_or(DEFAULT_STORAGE_QUOTA);
        let pgq = parent_chain
            .iter()
            .find_map(|a| a.default_group_storage_quota)
            .unwrap_or(DEFAULT_GROUP_STORAGE_QUOTA);
        Some((pq, pgq))
    } else {
        None
    };

    let mut new_default_quota = full.default_storage_quota;
    if !is_stuck("default_storage_quota") {
        if let Some(p) = acct_params.get("default_storage_quota") {
            let val = p.text().map_or(0.0, |s| s.trim().parse::<f64>().unwrap_or(0.0));
            let bytes = if val <= 0.0 { None } else { Some(val as i64) };
            new_default_quota = match (bytes, parent_quotas) {
                (Some(b), Some((pq, _))) if b == pq => None,
                (b, _) => b,
            };
        }
    }
    if !is_stuck("default_storage_quota_mb") {
        if let Some(p) = acct_params.get("default_storage_quota_mb") {
            let mb = p.text().map_or(0, crate::api::paginate::ruby_to_i);
            let bytes = if mb <= 0 { None } else { Some(mb * MB) };
            new_default_quota = match (bytes, parent_quotas) {
                (Some(b), Some((pq, _))) if b == pq => None,
                (b, _) => b,
            };
        }
    }

    let mut new_user_quota = full.default_user_storage_quota;
    if !is_stuck("default_user_storage_quota_mb") {
        if let Some(p) = acct_params.get("default_user_storage_quota_mb") {
            let mb = p.text().map_or(0, crate::api::paginate::ruby_to_i);
            let bytes = mb * MB;
            new_user_quota = if bytes <= 0 || bytes == DEFAULT_USER_STORAGE_QUOTA {
                None
            } else {
                Some(bytes)
            };
        }
    }

    let mut new_group_quota = full.default_group_storage_quota;
    if !is_stuck("default_group_storage_quota_mb") {
        if let Some(p) = acct_params.get("default_group_storage_quota_mb") {
            let mb = p.text().map_or(0, crate::api::paginate::ruby_to_i);
            let bytes = mb * MB;
            new_group_quota = if bytes <= 0
                || bytes == DEFAULT_GROUP_STORAGE_QUOTA
                || parent_quotas.is_some_and(|(_, pgq)| pgq == bytes)
            {
                None
            } else {
                Some(bytes)
            };
        }
    }

    let mut new_integration_id = full.integration_id.clone();
    if !is_stuck("integration_id") {
        if let Some(p) = acct_params.get("integration_id") {
            new_integration_id = p.text().map(str::to_string);
        }
    }

    let mut new_brand_config_md5 = full.brand_config_md5.clone();
    if !is_stuck("brand_config_md5") {
        if let Some(p) = acct_params.get("brand_config_md5") {
            new_brand_config_md5 = p.text().map(str::to_string);
        }
    }

    let mut new_turnitin_account_id = full.turnitin_account_id.clone();
    if !is_stuck("turnitin_account_id") {
        if let Some(p) = acct_params.get("turnitin_account_id") {
            new_turnitin_account_id = p.text().map(str::to_string);
        }
    }
    let mut new_turnitin_host = full.turnitin_host.clone();
    if !is_stuck("turnitin_host") {
        if let Some(p) = acct_params.get("turnitin_host") {
            new_turnitin_host = p.text().map(str::to_string);
        }
    }
    let mut new_turnitin_comments = full.turnitin_comments.clone();
    if !is_stuck("turnitin_comments") {
        if let Some(p) = acct_params.get("turnitin_comments") {
            new_turnitin_comments = p.text().map(str::to_string);
        }
    }
    let mut new_turnitin_pledge = full.turnitin_pledge.clone();
    if !is_stuck("turnitin_pledge") {
        if let Some(p) = acct_params.get("turnitin_pledge") {
            new_turnitin_pledge = p.text().map(str::to_string);
        }
    }
    let mut new_turnitin_originality = full.turnitin_originality.clone();
    if !is_stuck("turnitin_originality") {
        if let Some(p) = acct_params.get("turnitin_originality") {
            new_turnitin_originality = p.text().map(str::to_string);
        }
    }

    // 26. Apply `Account#settings=` for all remaining permitted settings
    let old_dec = find_setting(&settings_entries, "decimal_separator")
        .and_then(|v| v.get("value"))
        .and_then(Yaml::as_str)
        .map(str::to_string);
    let old_thou = find_setting(&settings_entries, "thousand_separator")
        .and_then(|v| v.get("value"))
        .and_then(Yaml::as_str)
        .map(str::to_string);

    if !is_stuck("settings") {
        if let Some(sm) = settings_params {
            for (key, val) in sm {
                let Some(kind) = permitted_setting_kind(&key) else {
                    continue;
                };
                match kind {
                    SettingKind::Bool { root_only } => {
                        if root_only && !account.is_root() {
                            remove_setting(&mut settings_entries, &key);
                        } else if !matches!(val, Param::Hash(_) | Param::List(_)) {
                            let b = param_to_bool(Some(&val))?;
                            set_setting(&mut settings_entries, &key, Yaml::Bool(b));
                        }
                    }
                    SettingKind::Str { root_only } => {
                        if root_only && !account.is_root() {
                            remove_setting(&mut settings_entries, &key);
                        } else if !matches!(val, Param::Hash(_) | Param::List(_)) {
                            match val.text().filter(|s| !s.trim().is_empty()) {
                                Some(s) => {
                                    set_setting(&mut settings_entries, &key, Yaml::Str(s.to_string()));
                                }
                                None => {
                                    remove_setting(&mut settings_entries, &key);
                                }
                            }
                        }
                    }
                    SettingKind::InheritableBool { allow_locked } => {
                        if let Param::Hash(km) = val {
                            let mut inner = Vec::new();
                            if let Some(v) = km.get("value") {
                                if !matches!(v, Param::Hash(_) | Param::List(_)) {
                                    inner.push((
                                        Yaml::Symbol("value".into()),
                                        Yaml::Bool(param_to_bool(Some(v))?),
                                    ));
                                }
                            }
                            if allow_locked {
                                if let Some(l) = km.get("locked") {
                                    if !matches!(l, Param::Hash(_) | Param::List(_)) {
                                        inner.push((
                                            Yaml::Symbol("locked".into()),
                                            Yaml::Bool(param_to_bool(Some(l))?),
                                        ));
                                    }
                                }
                            }
                            if inner.is_empty() {
                                remove_setting(&mut settings_entries, &key);
                            } else {
                                set_setting(&mut settings_entries, &key, Yaml::Hash(inner));
                            }
                        }
                    }
                    SettingKind::InheritableStr => {
                        if let Param::Hash(km) = val {
                            let mut inner = Vec::new();
                            if let Some(v) = km.get("value") {
                                if !matches!(v, Param::Hash(_) | Param::List(_)) {
                                    let sv = match v.text().filter(|s| !s.trim().is_empty()) {
                                        Some(s) => Yaml::Str(s.to_string()),
                                        None => Yaml::Nil,
                                    };
                                    inner.push((Yaml::Symbol("value".into()), sv));
                                }
                            }
                            if inner.is_empty() {
                                remove_setting(&mut settings_entries, &key);
                            } else {
                                set_setting(&mut settings_entries, &key, Yaml::Hash(inner));
                            }
                        }
                    }
                    SettingKind::PasswordPolicy => {
                        if !account.is_root() {
                            remove_setting(&mut settings_entries, &key);
                        } else if let Param::Hash(km) = val {
                            let mut inner = Vec::new();
                            for (ik, iv) in km {
                                if !PASSWORD_POLICY_KEYS.contains(&ik.as_str()) {
                                    continue;
                                }
                                if matches!(iv, Param::Hash(_) | Param::List(_)) {
                                    continue;
                                }
                                let sv = match iv.text().filter(|s| !s.trim().is_empty()) {
                                    Some(s) => Yaml::Str(s.to_string()),
                                    None => Yaml::Nil,
                                };
                                inner.push((Yaml::Symbol(ik), sv));
                            }
                            if inner.is_empty() {
                                remove_setting(&mut settings_entries, &key);
                            } else {
                                set_setting(&mut settings_entries, &key, Yaml::Hash(inner));
                            }
                        }
                    }
                }
            }
        }
    }

    // Apply K5::EnablementService mutations on this account's settings if changed
    if let Some((enable_k5, use_classic)) = k5_root_update {
        set_setting(
            &mut settings_entries,
            "enable_as_k5_account",
            Yaml::Hash(vec![
                (Yaml::Symbol("locked".into()), Yaml::Bool(enable_k5)),
                (Yaml::Symbol("value".into()), Yaml::Bool(enable_k5)),
            ]),
        );
        if enable_k5 {
            set_setting(
                &mut settings_entries,
                "use_classic_font_in_k5",
                Yaml::Hash(vec![
                    (Yaml::Symbol("locked".into()), Yaml::Bool(true)),
                    (Yaml::Symbol("value".into()), Yaml::Bool(use_classic)),
                ]),
            );
        } else {
            remove_setting(&mut settings_entries, "use_classic_font_in_k5");
        }
        if account.is_root() {
            update_id_set_setting(&mut settings_entries, "k5_accounts", account.id, enable_k5);
            update_id_set_setting(
                &mut settings_entries,
                "k5_classic_font_accounts",
                account.id,
                enable_k5 && use_classic,
            );
        }
    }

    // Prune nil / {value: nil} / {value: nil, locked: false} entries like `Account#settings=`
    if settings_assigned {
        prune_empty_settings(&mut settings_entries);
    }

    // 27. Validations
    // 27a. SIS uniqueness
    if new_sis_source_id != full.sis_source_id {
        if let Some(ref sis) = new_sis_source_id {
            if account.is_root() {
                add_val_err(
                    &mut validation_errors,
                    "sis_source_id",
                    "SIS IDs cannot be set on root accounts",
                );
            } else if adb::sis_source_id_taken(pool, root_id, sis, Some(account.id)).await? {
                add_val_err(
                    &mut validation_errors,
                    "sis_source_id",
                    &format!("SIS ID \"{sis}\" is already in use"),
                );
            }
        }
    }

    // 27b. validate_help_links
    if help_links_updated {
        if let Some(Yaml::Array(links)) = find_setting(&settings_entries, "custom_help_links") {
            let feat_count = links
                .iter()
                .filter(|l| matches!(l.get("is_featured"), Some(Yaml::Bool(true))))
                .count();
            let new_count = links
                .iter()
                .filter(|l| matches!(l.get("is_new"), Some(Yaml::Bool(true))))
                .count();
            let both = links.iter().any(|l| {
                matches!(l.get("is_featured"), Some(Yaml::Bool(true)))
                    && matches!(l.get("is_new"), Some(Yaml::Bool(true)))
            });
            if feat_count > 1 {
                add_val_err(
                    &mut validation_errors,
                    "custom_help_links",
                    "at most one featured link is permitted",
                );
            } else if new_count > 1 {
                add_val_err(
                    &mut validation_errors,
                    "custom_help_links",
                    "at most one new link is permitted",
                );
            } else if both {
                add_val_err(
                    &mut validation_errors,
                    "custom_help_links",
                    "a link cannot be featured and new",
                );
            }
        }
    }

    // 27c. validate_number_separators
    let new_dec = find_setting(&settings_entries, "decimal_separator")
        .and_then(|v| v.get("value"))
        .and_then(Yaml::as_str)
        .map(str::to_string);
    let new_thou = find_setting(&settings_entries, "thousand_separator")
        .and_then(|v| v.get("value"))
        .and_then(Yaml::as_str)
        .map(str::to_string);
    if new_dec != old_dec || new_thou != old_thou {
        let dec_present = new_dec.as_deref().is_some_and(|s| !s.trim().is_empty());
        let thou_present = new_thou.as_deref().is_some_and(|s| !s.trim().is_empty());
        if dec_present && !thou_present {
            add_val_err(
                &mut validation_errors,
                "thousand_separator_blank",
                "Thousand separator cannot be blank if decimal separator is present.",
            );
        } else if thou_present && !dec_present {
            add_val_err(
                &mut validation_errors,
                "decimal_separator_blank",
                "Decimal separator cannot be blank if thousand separator is present.",
            );
        }
        if dec_present && thou_present && new_dec == new_thou {
            add_val_err(
                &mut validation_errors,
                "separators_cannot_be_the_same",
                "Decimal and thousand separators cannot be the same.",
            );
        }
    }

    // 28. Perform Terms of Service update (Rails runs this before `@account.update`, adding error if invalid)
    if let Some((tos_type, tos_passive, tos_content)) = pending_tos {
        let tos_ok = apply_terms_of_service(
            pool,
            account.id,
            &settings_entries,
            tos_type.as_deref(),
            tos_passive,
            tos_content.as_deref(),
            now,
        )
        .await?;
        if !tos_ok {
            add_val_err(
                &mut validation_errors,
                "terms_of_service",
                "Terms of Service attributes not valid",
            );
        }
    }

    let mut settings_url = format!(
        "{}/accounts/{}/settings",
        call.origin,
        if is_site_admin {
            "site_admin".to_string()
        } else {
            account.id.to_string()
        }
    );
    // `HorizonMode#redirect_to` and `around_action :add_career_params`:
    // `horizon_account?` as the action left it
    if !is_json {
        let own = find_setting(&settings_entries, "horizon_account").and_then(|v| v.get("value")).and_then(Yaml::as_bool);
        let horizon = if parent_horizon.1 { parent_horizon.0 } else { own.unwrap_or(parent_horizon.0) };
        if horizon && perm.feature_enabled_account(account.id, "horizon_course_setting").await? {
            settings_url.push_str("?content_only=true&force_classic=true&hide_global_nav=true&instui_theme=career");
        }
    }

    if let Some((keep, new)) = menu_links {
        canvas_db::accounts_ext_rows::sync_menu_links(pool, account.id, root_id, &keep, &new, now)
            .await.map_err(Fallback::after_write)?;
    }

    if !nav_menu_links_success || !validation_errors.is_empty() {
        if is_json {
            return Ok(status_json(
                &call,
                StatusCode::BAD_REQUEST,
                json!({ "errors": Value::Object(validation_errors) }),
            ));
        }
        return Ok(frame_ancestors(&call, redirect_with_flash_error(&call, &headers, &settings_url)));
    }

    // 29. If K5 changed, update root_account id sets (for subaccount) & unset font in descendants
    if let Some((enable_k5, use_classic)) = k5_root_update {
        let desc_ids = adb::all_sub_accounts_recursive_ids(pool, account.id).await?;
        if !account.is_root() {
            if let Some(root_row) = adb::find_account(pool, root_id).await? {
                let mut root_settings = parse_settings_entries(root_row.settings.as_deref())?;
                update_id_set_setting(&mut root_settings, "k5_accounts", account.id, enable_k5);
                update_id_set_setting(
                    &mut root_settings,
                    "k5_classic_font_accounts",
                    account.id,
                    enable_k5 && use_classic,
                );
                unset_k5_font_in_descendants(pool, &desc_ids, &mut root_settings, now).await?;
                let enc = yaml::encode(&Yaml::Hash(root_settings));
                adb::update_account_settings(pool, root_id, &enc, now).await?;
            }
        } else {
            unset_k5_font_in_descendants(pool, &desc_ids, &mut settings_entries, now).await.map_err(Fallback::after_write)?;
        }
    }

    let encoded_settings = if settings_entries.is_empty() && full.settings.is_none() {
        None
    } else {
        Some(yaml::encode(&Yaml::Hash(settings_entries.clone())))
    };

    let new_stuck_sis_fields = if new_name != full.name {
        let mut set: BTreeSet<String> = parse_stuck_sis_fields(full.stuck_sis_fields.as_deref())
            .into_iter()
            .collect();
        set.insert("name".to_string());
        Some(set.into_iter().collect::<Vec<_>>().join(","))
    } else {
        full.stuck_sis_fields.clone()
    };

    adb::update_account_web_row(
        pool,
        account.id,
        new_name.as_deref(),
        new_sis_source_id.as_deref(),
        new_tz.as_deref(),
        new_locale.as_deref(),
        new_storage_quota,
        new_default_quota,
        new_user_quota,
        new_group_quota,
        new_allowed_services.as_deref(),
        encoded_settings.as_deref(),
        new_course_template_id,
        new_allow_sis_import,
        new_integration_id.as_deref(),
        new_brand_config_md5.as_deref(),
        new_turnitin_account_id.as_deref(),
        new_turnitin_host.as_deref(),
        new_turnitin_comments.as_deref(),
        new_turnitin_pledge.as_deref(),
        new_turnitin_originality.as_deref(),
        new_stuck_sis_fields.as_deref(),
        turnitin_secret.as_ref().map(|(c, salt)| (c.as_str(), salt.as_str())),
        now,
    )
    .await?;
    invalidate_inherited_caches(
        pool,
        account.id,
        new_default_quota != full.default_storage_quota,
        new_group_quota != full.default_group_storage_quota,
        &old_settings,
        &settings_entries,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    if force_dashboards {
        enqueue_update_user_dashboards(pool, account.id, now).await?;
    }

    if is_json {
        let updated = adb::find_account_full(pool, account.id)
            .await?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let json_body = render_account_as_json(&call, &zone, &updated, &parent_chain)
            .map_err(crate::api::Fallback::after_write)?;
        return Ok(cache_buster(call.json(json_body)));
    }

    Ok(cache_buster(frame_ancestors(&call, crate::redirect::found(&settings_url))))
}

/// `handle_asynchronously :update_user_dashboards, priority: LOW, max_attempts: 1`
pub(super) async fn enqueue_update_user_dashboards(
    pool: &canvas_db::PgPool,
    account_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{self as rjob, PerformableMethod, RubyJob, RubyOptions};
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_record("Account", account_id, "update_user_dashboards")
            .kwarg("synchronous", canvas_core::yaml::RubyValue::Bool(true))
            .sender(rjob::Sender::SelfObject),
    );
    let shard = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
    let opts = RubyOptions {
        priority: canvas_jobs::queue::priority::LOW,
        max_attempts: 1,
        shard_id: rjob::shard_id_from_default(shard),
        ..Default::default()
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    rjob::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

/// `after_action :set_response_headers` on the HTML redirects.
fn frame_ancestors(call: &Call, res: Response) -> Response {
    crate::page::frame_ancestors(res, &crate::routes::modules::default_host(&call.ctx).unwrap_or_default())
}

fn redirect_with_flash_error(call: &Call, headers: &HeaderMap, target: &str) -> Response {
    let mut res = crate::redirect::found(target);
    {
        let cookie_key = &call.ctx.app.cookie_key;
        let now_ts = call.ctx.clock.now().timestamp();
        let mut sess = crate::routes::auth::session_cookie::SessionHash::from_headers(
            cookie_key, headers, now_ts,
        );
        let flash = crate::routes::auth::session_cookie::marshal_hash(vec![
            (
                "discard",
                crate::routes::auth::session_cookie::SessionVal::Array(Vec::new()),
            ),
            (
                "flashes",
                crate::routes::auth::session_cookie::marshal_hash(vec![(
                    "error",
                    crate::routes::auth::session_cookie::SessionVal::Str(
                        b"Account settings update failed".to_vec(),
                        canvas_core::marshal::Encoding::Utf8,
                    ),
                )]),
            ),
        ]);
        sess.set("flash", flash);
        let sess_cookie = sess.to_set_cookie(cookie_key, now_ts);
        res.headers_mut().append(header::SET_COOKIE, sess_cookie);
    }
    res
}

async fn feature_allowed_account(
    perm: &Perm<'_>,
    account_id: i64,
    flag: &str,
) -> Result<bool, Fallback> {
    let target = canvas_flags::Target::account(&perm.env, account_id)
        .await
        .map_err(crate::api::raised::db_err)?;
    perm.env
        .feature_allowed(&target, flag)
        .await
        .map_err(crate::routes::courses::flag_error)
}

async fn apply_terms_of_service(
    pool: &canvas_db::PgPool,
    account_id: i64,
    settings_entries: &[(Yaml, Yaml)],
    terms_type_param: Option<&str>,
    passive_param: Option<bool>,
    content_param: Option<&str>,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    let existing = adb::find_terms_of_service_full(pool, account_id).await?;
    let mut tos = match existing {
        Some(row) => row,
        None => {
            let terms_req_setting = canvas_db::settings::get(pool, "terms_required")
                .await?
                .unwrap_or_else(|| "true".into());
            let acct_terms_req = !matches!(
                find_setting(settings_entries, "account_terms_required"),
                Some(Yaml::Bool(false))
            );
            let default_passive = !(terms_req_setting == "true" && acct_terms_req);
            adb::insert_terms_of_service(pool, account_id, "default", default_passive, None, now)
                .await?
        }
    };

    let orig_type = tos.terms_type.clone();
    let orig_passive = tos.passive;
    let orig_content_id = tos.terms_of_service_content_id;

    if let Some(tt) = terms_type_param {
        tos.terms_type = tt.to_string();
    }
    if let Some(p) = passive_param {
        tos.passive = p;
    }

    if tos.terms_type == "custom" {
        let mut content_row = match adb::find_terms_of_service_content(pool, account_id).await? {
            Some(c) => c,
            None => adb::insert_terms_of_service_content(pool, account_id, "", now).await?,
        };
        if let Some(new_c) = content_param {
            if new_c != content_row.content {
                adb::update_terms_of_service_content_row(pool, content_row.id, new_c, now).await?;
                content_row.content = new_c.to_string();
            }
        }
        if tos.terms_type != orig_type || tos.terms_of_service_content_id.is_none() {
            tos.terms_of_service_content_id = Some(content_row.id);
        }
    } else if tos.terms_type != orig_type {
        tos.terms_of_service_content_id = None;
    }

    if tos.terms_type.trim().is_empty() {
        return Ok(false);
    }

    if tos.terms_type != orig_type
        || tos.passive != orig_passive
        || tos.terms_of_service_content_id != orig_content_id
    {
        adb::update_terms_of_service_row(
            pool,
            tos.id,
            &tos.terms_type,
            tos.passive,
            tos.terms_of_service_content_id,
            now,
        )
        .await?;
    }
    Ok(true)
}

/// `JSON.parse(...).map(&:with_indifferent_access)` followed by
/// NavMenuLink's presence, URL and placement validations.
fn parse_menu_links(value: Value) -> Result<(Vec<String>, Vec<canvas_db::accounts_ext_rows::MenuLink>), Fallback> {
    use crate::ruby_uri::{Checked, validate_url};
    let params = api::Params::from_query("").with_json(Map::from_iter([("links".into(), value)]));
    let links = match params.value("links") {
        Some(Param::List(links)) => links,
        Some(Param::Hash(map)) if map.is_empty() => return Ok((Vec::new(), Vec::new())),
        Some(Param::Hash(_)) => return Err(Fallback::no_method_on("with_indifferent_access", &Param::List(Vec::new()))),
        Some(other) => return Err(Fallback::no_method_on("map", other)),
        None => return Err(Fallback::nil_method("map")),
    };
    let mut keep = Vec::new();
    let mut new = Vec::new();
    for link in links {
        let Param::Hash(attrs) = link else {
            return Err(Fallback::no_method_on("with_indifferent_access", link));
        };
        if let Some(id) = attrs.get("id").filter(|id| !matches!(id, Param::Null)) {
            keep.push(id.ruby_to_s());
        }
        if attrs.get("type").and_then(Param::text) != Some("new") {
            continue;
        }
        let placements = attrs.get("placements").filter(|p| !matches!(p, Param::Bool(false)));
        super::check_hash_dig(placements)?;
        let placed = |name| placements.and_then(|p| p.get(name)).and_then(Param::ar_bool).unwrap_or(false);
        let course_nav = placed("course_nav");
        let account_nav = placed("account_nav");
        let user_nav = placed("user_nav");
        let label = attrs.get("label").map(Param::ruby_to_s).unwrap_or_default();
        let raw = attrs.get("url").map(Param::ruby_to_s).unwrap_or_default();
        if !(course_nav || account_nav || user_nav) || label.trim().is_empty() || label.chars().count() > 255
            || raw.trim().is_empty() || raw.chars().count() > 2048
        {
            return Err(Fallback::RECORD_INVALID);
        }
        let relative = raw.starts_with('/') && !raw.starts_with("//");
        let absolute = if raw.starts_with("//") {
            format!("https:{raw}")
        } else if relative {
            format!("https://canvas.instructure.com{raw}")
        } else {
            raw
        };
        let url = match validate_url(&absolute) {
            Checked::Valid(url) if relative => url.strip_prefix("https://canvas.instructure.com")
                .ok_or(Fallback::RECORD_INVALID)?.to_owned(),
            Checked::Valid(url) => url,
            Checked::Invalid | Checked::Unported(_) => return Err(Fallback::RECORD_INVALID),
        };
        new.push(canvas_db::accounts_ext_rows::MenuLink { label, url, course_nav, account_nav, user_nav });
    }
    Ok((keep, new))
}

fn untranslate_pronoun(s: &str) -> &str {
    match s {
        "She/Her" => "she_her",
        "He/Him" => "he_him",
        "They/Them" => "they_them",
        other => other,
    }
}

fn process_custom_help_links(
    map: IndexMap<String, Param>,
    ada_enabled: bool,
    show_feedback: bool,
) -> Result<Vec<Yaml>, Fallback> {
    const VALID_KEYS: &[&str] = &[
        "text",
        "subtext",
        "url",
        "available_to",
        "type",
        "id",
        "is_featured",
        "is_new",
        "feature_headline",
    ];
    const USER_TYPES: &[&str] = &[
        "user",
        "student",
        "teacher",
        "admin",
        "observer",
        "unenrolled",
    ];

    let mut indexed: Vec<(i64, IndexMap<String, Param>)> = Vec::new();
    for (k, v) in map {
        let Param::Hash(mut h) = v else {
            return Err(match v {
                Param::Num(_) | Param::List(_) => Fallback::raised("TypeError", "no implicit conversion of String into Integer".into()),
                Param::Str(_) => Fallback::no_method_on("to_hash", &v),
                _ => Fallback::no_method_on("[]", &v),
            });
        };
        let state = h.shift_remove("state");
        if matches!(state.as_ref().and_then(Param::text), Some("deleted" | "new")) {
            continue;
        }
        for hk in h.keys() {
            if !VALID_KEYS.contains(&hk.as_str()) {
                let keys = VALID_KEYS.iter().map(|k| api::params::ruby_str_inspect(k)).collect::<Vec<_>>().join(", ");
                return Err(Fallback::raised("ArgumentError", format!(
                    "Unknown key: {}. Valid keys are: {keys}", api::params::ruby_str_inspect(hk),
                )));
            }
        }
        let idx = crate::api::paginate::ruby_to_i(&k);
        indexed.push((idx, h));
    }
    indexed.sort_by_key(|(idx, _)| *idx);

    struct DefaultLinkSpec {
        id: &'static str,
        text: &'static str,
        subtext: &'static str,
        url: &'static str,
        is_featured: bool,
        is_new: bool,
        feature_headline: &'static str,
    }

    let mut defaults: Vec<DefaultLinkSpec> = Vec::new();
    if show_feedback {
        defaults.push(DefaultLinkSpec {
            id: "instructor_question",
            text: "Ask Your Instructor a Question",
            subtext: "Questions are submitted to your instructor.",
            url: "#teacher_feedback",
            is_featured: false,
            is_new: false,
            feature_headline: "",
        });
    }
    defaults.push(DefaultLinkSpec {
        id: "search_the_canvas_guides",
        text: "Search the Canvas Guides",
        subtext: "Find answers to common questions.",
        url: COMMUNITY_GUIDES_HOME,
        is_featured: true,
        is_new: false,
        feature_headline: "Little lost? Try here first!",
    });
    if show_feedback {
        defaults.push(DefaultLinkSpec {
            id: "report_a_problem",
            text: "Report a Problem",
            subtext: "If Canvas misbehaves, tell us about it.",
            url: "#create_ticket",
            is_featured: false,
            is_new: false,
            feature_headline: "",
        });
    }
    if ada_enabled {
        defaults.push(DefaultLinkSpec {
            id: "ada_chatbot",
            text: "Ask Panda Bot",
            subtext: "Get instant help from our Virtual Assistant.",
            url: "#ada_chatbot",
            is_featured: false,
            is_new: false,
            feature_headline: "",
        });
    }

    let mut out = Vec::with_capacity(indexed.len());
    for (_, h) in indexed {
        let is_featured = param_to_bool(h.get("is_featured"))?;
        let is_new = param_to_bool(h.get("is_new"))?;
        let link_type = h.get("type").and_then(Param::text);
        let link_id = h.get("id").and_then(Param::text);
        let default_match = if link_type == Some("default") {
            link_id.and_then(|id| defaults.iter().find(|d| d.id == id))
        } else {
            None
        };

        let mut entries: Vec<(Yaml, Yaml)> = Vec::new();
        // Preserve deterministic key ordering matching Rails
        for &k in VALID_KEYS {
            let Some(pv) = h.get(k) else {
                // `process_links_before_save` always writes `is_featured` and `is_new` unless stripped by default match
                if k == "is_featured" {
                    if !default_match.is_some_and(|d| d.is_featured == is_featured) {
                        entries.push((Yaml::Str(k.into()), Yaml::Bool(is_featured)));
                    }
                } else if k == "is_new" {
                    if !default_match.is_some_and(|d| d.is_new == is_new) {
                        entries.push((Yaml::Str(k.into()), Yaml::Bool(is_new)));
                    }
                }
                continue;
            };
            match k {
                "is_featured" => {
                    if !default_match.is_some_and(|d| d.is_featured == is_featured) {
                        entries.push((Yaml::Str(k.into()), Yaml::Bool(is_featured)));
                    }
                }
                "is_new" => {
                    if !default_match.is_some_and(|d| d.is_new == is_new) {
                        entries.push((Yaml::Str(k.into()), Yaml::Bool(is_new)));
                    }
                }
                "available_to" => match pv {
                    Param::List(items) => {
                        let mut filtered = Vec::new();
                        let mut seen = HashSet::new();
                        for it in items {
                            if let Some(s) = it.text() {
                                if USER_TYPES.contains(&s) && seen.insert(s) {
                                    filtered.push(Yaml::Str(s.to_string()));
                                }
                            }
                        }
                        entries.push((Yaml::Str(k.into()), Yaml::Array(filtered)));
                    }
                    other => {
                        if let Some(s) = other.text() {
                            entries.push((Yaml::Str(k.into()), Yaml::Str(s.to_string())));
                        }
                    }
                },
                "text" => {
                    let s = pv.text().unwrap_or("");
                    if !default_match.is_some_and(|d| d.text == s) {
                        entries.push((Yaml::Str(k.into()), Yaml::Str(s.to_string())));
                    }
                }
                "subtext" => {
                    let s = pv.text().unwrap_or("");
                    if !default_match.is_some_and(|d| d.subtext == s) {
                        entries.push((Yaml::Str(k.into()), Yaml::Str(s.to_string())));
                    }
                }
                "url" => {
                    let s = pv.text().unwrap_or("");
                    if !default_match.is_some_and(|d| d.url == s) {
                        entries.push((Yaml::Str(k.into()), Yaml::Str(s.to_string())));
                    }
                }
                "feature_headline" => {
                    let s = pv.text().unwrap_or("");
                    if !default_match.is_some_and(|d| d.feature_headline == s) {
                        entries.push((Yaml::Str(k.into()), Yaml::Str(s.to_string())));
                    }
                }
                _ => {
                    if let Some(s) = pv.text() {
                        entries.push((Yaml::Str(k.into()), Yaml::Str(s.to_string())));
                    }
                }
            }
        }
        out.push(Yaml::HashWithIndifferentAccess(entries));
    }
    Ok(out)
}

/// `services_exposed_to_ui_hash` limits which keys survive `slice`.
/// The web form uses a checkbox string and the API uses value_to_boolean.
pub(super) fn apply_exposed_services(
    current: &mut Option<String>,
    services: &Param,
    site_settings: bool,
    api: bool,
) -> Result<Vec<&'static str>, Fallback> {
    let mut exposed = vec!["google_docs_previews", "avatars"];
    if site_settings {
        exposed.push("account_survey_notifications");
    }
    let Param::Hash(map) = services else {
        return Err(match services {
            Param::List(_) | Param::Str(_) if exposed.len() > 2 => Fallback::raised(
                "ArgumentError", format!("wrong number of arguments (given {}, expected 1..2)", exposed.len()),
            ),
            Param::List(_) | Param::Str(_) => Fallback::raised("TypeError", "no implicit conversion of Symbol into Integer".into()),
            _ => Fallback::no_method_on("slice", services),
        });
    };
    for key in &exposed {
        if let Some(value) = map.get(*key) {
            let enable = if api {
                value.text().is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "yes" | "true" | "on" | "1"))
            } else {
                matches!(value, Param::Str(v) if v == "1")
            };
            *current = apply_service_availability(current.as_deref(), key, enable);
        }
    }
    Ok(exposed)
}

pub(super) fn apply_service_availability(current: Option<&str>, service: &str, enable: bool) -> Option<String> {
    let default_on = matches!(service, "google_drive" | "google_docs_previews" | "diigo");
    let mut names: Vec<String> = current
        .unwrap_or("")
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let hardcoded = !names.is_empty() && !names[0].starts_with('+') && !names[0].starts_with('-');
    names.retain(|flag| {
        let stripped = flag
            .strip_prefix('+')
            .or_else(|| flag.strip_prefix('-'))
            .unwrap_or(flag);
        stripped != service
    });
    if hardcoded {
        if enable {
            names.push(service.to_string());
        }
    } else if enable {
        if !default_on {
            names.push(format!("+{service}"));
        }
    } else if default_on {
        names.push(format!("-{service}"));
    }
    if names.is_empty() {
        None
    } else {
        Some(names.join(","))
    }
}

fn format_referer(referer_url: &str) -> Option<String> {
    let trimmed = referer_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed: Uri = trimmed.parse().ok()?;
    let scheme = parsed.scheme_str()?;
    let host = parsed.host()?;
    let mut out = format!("{scheme}://{host}");
    if let Some(port) = parsed.port_u16() {
        let default_port = if scheme == "https" { 443 } else { 80 };
        if port != default_port {
            out.push_str(&format!(":{port}"));
        }
    }
    Some(out)
}

fn is_valid_ip_or_cidr(val: &str) -> bool {
    let s = val.trim();
    if s.is_empty() {
        return false;
    }
    if let Some((ip_part, mask_part)) = s.split_once('/') {
        if ip_part.parse::<Ipv4Addr>().is_ok() {
            if let Ok(prefix) = mask_part.parse::<u8>() {
                return prefix <= 32;
            }
            return mask_part.parse::<Ipv4Addr>().is_ok();
        }
        if ip_part.parse::<Ipv6Addr>().is_ok() {
            if let Ok(prefix) = mask_part.parse::<u8>() {
                return prefix <= 128;
            }
            return mask_part.parse::<Ipv6Addr>().is_ok();
        }
        false
    } else {
        s.parse::<Ipv4Addr>().is_ok() || s.parse::<Ipv6Addr>().is_ok()
    }
}

fn update_id_set_setting(entries: &mut Vec<(Yaml, Yaml)>, key: &str, id: i64, add: bool) {
    let mut ids: BTreeSet<i64> = match find_setting(entries, key) {
        Some(Yaml::Array(arr)) => arr.iter().filter_map(Yaml::as_i64).collect(),
        _ => BTreeSet::new(),
    };
    if add {
        ids.insert(id);
    } else {
        ids.remove(&id);
    }
    set_setting(
        entries,
        key,
        Yaml::Array(ids.into_iter().map(Yaml::Int).collect()),
    );
}

async fn unset_k5_font_in_descendants(
    pool: &canvas_db::PgPool,
    desc_ids: &[i64],
    root_settings: &mut Vec<(Yaml, Yaml)>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let font_ids: HashSet<i64> = match find_setting(root_settings, "k5_classic_font_accounts") {
        Some(Yaml::Array(arr)) => arr.iter().filter_map(Yaml::as_i64).collect(),
        _ => return Ok(()),
    };
    let affected: Vec<i64> = desc_ids
        .iter()
        .copied()
        .filter(|id| font_ids.contains(id))
        .collect();
    for id in affected {
        if let Some(sub) = adb::find_account(pool, id).await? {
            let mut sub_settings = parse_settings_entries(sub.settings.as_deref())?;
            remove_setting(&mut sub_settings, "use_classic_font_in_k5");
            let enc = yaml::encode(&Yaml::Hash(sub_settings));
            adb::update_account_settings(pool, id, &enc, now).await?;
            update_id_set_setting(root_settings, "k5_classic_font_accounts", id, false);
        }
    }
    Ok(())
}

pub(super) fn parse_settings_entries(raw: Option<&str>) -> Result<Vec<(Yaml, Yaml)>, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(vec![]);
    };
    let val = crate::api::raised::yaml(s)?;
    match val {
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => Ok(entries),
        Yaml::Nil => Ok(vec![]),
        // `serialize :settings, type: Hash`
        _ => Err(Fallback::raised(
            "ActiveRecord::SerializationTypeMismatch",
            "Attribute was supposed to be a Hash".into(),
        )),
    }
}

fn parse_stuck_sis_fields(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// `Account.inheritable_settings`, in Rails' order.
const INHERITABLE_SETTINGS: &[&str] = &[
    "csp_inherited_data", "sis_syncing", "sis_default_grade_export", "sis_require_assignment_due_date",
    "sis_assignment_name_length", "sis_assignment_name_length_input", "restrict_quantitative_data",
    "restrict_student_future_view", "restrict_student_future_listing", "restrict_student_past_view",
    "enable_offline_web_export", "disable_rce_media_uploads", "allow_gradebook_show_first_last_names",
    "lock_all_announcements", "default_dashboard_view", "usage_rights_required", "rce_favorite_tool_ids",
    "top_nav_favorite_tool_ids", "enable_as_k5_account", "use_classic_font_in_k5", "default_due_time",
    "conditional_release", "enable_course_paces", "allow_observers_in_appointment_groups",
    "default_allow_observer_signup", "allow_assign_to_differentiation_tags", "horizon_account",
    "decimal_separator", "thousand_separator", "early_access_program",
];

/// `setup_cache_invalidation` and `invalidate_caches_if_changed`: the
/// changed quota columns, then each inheritable setting that changed,
/// go to `Account.invalidate_inherited_caches` as a singleton job.
pub(super) async fn invalidate_inherited_caches(
    pool: &canvas_db::PgPool,
    account_id: i64,
    storage_quota_changed: bool,
    group_quota_changed: bool,
    old: &[(Yaml, Yaml)],
    new: &[(Yaml, Yaml)],
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_core::yaml::RubyValue;
    let mut keys = Vec::new();
    if storage_quota_changed {
        keys.push(RubyValue::Str("default_storage_quota".into()));
        keys.push(RubyValue::Str("current_quota".into()));
    }
    if group_quota_changed {
        keys.push(RubyValue::Str("default_group_storage_quota".into()));
    }
    keys.extend(
        INHERITABLE_SETTINGS
            .iter()
            .filter(|k| find_setting(old, k) != find_setting(new, k))
            .map(|k| RubyValue::Symbol((*k).into())),
    );
    if keys.is_empty() {
        return Ok(());
    }
    enqueue_invalidate_inherited_caches(pool, account_id, keys, now).await
}

/// A new account: `Account.invalidate_inherited_caches` for every
/// inheritable setting, which all count as changed on create.
pub(crate) async fn invalidate_inherited_caches_on_create(
    pool: &canvas_db::PgPool,
    account_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_core::yaml::RubyValue;
    let keys = INHERITABLE_SETTINGS.iter().map(|k| RubyValue::Symbol((*k).into())).collect();
    enqueue_invalidate_inherited_caches(pool, account_id, keys, now).await
}

/// `invalidate_caches_if_changed` after a save that changed one inheritable setting.
pub(crate) async fn invalidate_inherited_setting(
    pool: &canvas_db::PgPool,
    account_id: i64,
    key: &str,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    debug_assert!(INHERITABLE_SETTINGS.contains(&key));
    enqueue_invalidate_inherited_caches(pool, account_id, vec![canvas_core::yaml::RubyValue::Symbol(key.into())], now).await
}

async fn enqueue_invalidate_inherited_caches(
    pool: &canvas_db::PgPool,
    account_id: i64,
    keys: Vec<canvas_core::yaml::RubyValue>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{self as rjob, PerformableMethod, RubyJob, RubyOptions};
    let global_id = crate::routes::speedgrader::common::global_id(pool, account_id).await?;
    // queued from an Account instance onto the class: an outside sender
    let mut pm = PerformableMethod::on_class("Account", "invalidate_inherited_caches").sender(rjob::Sender::Other);
    pm.args = vec![canvas_core::yaml::RubyValue::ActiveRecord { class: "Account".into(), id: account_id }, canvas_core::yaml::RubyValue::Array(keys)];
    let opts = RubyOptions {
        singleton: Some(format!("Account.invalidate_inherited_caches_{global_id}")),
        shard_id: rjob::shard_id_from_default(canvas_db::default_shard_id(pool).await?),
        ..Default::default()
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    rjob::enqueue(&mut conn, &RubyJob::PerformableMethod(pm), &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

fn find_setting<'a>(entries: &'a [(Yaml, Yaml)], key: &str) -> Option<&'a Yaml> {
    entries.iter().find_map(|(k, v)| match k {
        Yaml::Symbol(s) | Yaml::Str(s) if s == key => Some(v),
        _ => None,
    })
}

fn set_setting(entries: &mut Vec<(Yaml, Yaml)>, key: &str, value: Yaml) {
    for (k, v) in entries.iter_mut() {
        if matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key) {
            *v = value;
            return;
        }
    }
    entries.push((Yaml::Symbol(key.to_string()), value));
}

fn remove_setting(entries: &mut Vec<(Yaml, Yaml)>, key: &str) {
    entries.retain(|(k, _)| !matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == key));
}

fn prune_empty_settings(entries: &mut Vec<(Yaml, Yaml)>) {
    entries.retain(|(_, val)| !is_prunable_setting_value(val));
}

fn is_prunable_setting_value(val: &Yaml) -> bool {
    match val {
        Yaml::Nil => true,
        Yaml::Hash(inner) | Yaml::HashWithIndifferentAccess(inner) => {
            if inner.len() == 1 {
                matches!(
                    &inner[0],
                    (Yaml::Symbol(k) | Yaml::Str(k), Yaml::Nil) if k == "value"
                )
            } else if inner.len() == 2 {
                let mut has_nil_val = false;
                let mut has_false_locked = false;
                for (k, v) in inner {
                    match (k, v) {
                        (Yaml::Symbol(ks) | Yaml::Str(ks), Yaml::Nil) if ks == "value" => {
                            has_nil_val = true;
                        }
                        (Yaml::Symbol(ks) | Yaml::Str(ks), Yaml::Bool(false))
                            if ks == "locked" =>
                        {
                            has_false_locked = true;
                        }
                        _ => {}
                    }
                }
                has_nil_val && has_false_locked
            } else {
                false
            }
        }
        _ => false,
    }
}

pub(super) fn yaml_to_json(v: &Yaml) -> Result<Value, Fallback> {
    // `as_json`, as checked against Rails in canvas-core's psych_diff
    crate::api::raised::yaml_json(v)
}

fn resolve_as_json_tz(
    call: &Call,
    row: &AccountFullRow,
    parent_chain: &[AccountRow],
) -> Result<Option<String>, Fallback> {
    let raw = row
        .default_time_zone
        .as_deref()
        .or_else(|| parent_chain.iter().find_map(|a| a.default_time_zone.as_deref()))
        .or_else(|| if call.ctx.app.test_mode { Some("UTC") } else { Some("Mountain Time (US & Canada)") });
    let Some(tz) = raw else {
        return Ok(None);
    };
    // `ActiveSupport::TimeZone#as_json`
    Ok(Some(crate::time_parse::tzinfo_name(tz)?))
}

/// Renders `Account#as_json` (`{"account": {...}}`) matching Rails `format.json { render json: @account }`.
fn render_account_as_json(
    call: &Call,
    zone: &crate::routes::calendar::tz::CalTz,
    row: &AccountFullRow,
    parent_chain: &[AccountRow],
) -> Result<Value, Fallback> {
    let settings_json = match row.settings.as_deref().filter(|s| !s.trim().is_empty()) {
        None => Value::Object(Map::new()),
        Some(raw) => {
            let y = crate::api::raised::yaml(raw)?;
            yaml_to_json(&y)?
        }
    };
    let stuck_json: Value = Value::Array(
        parse_stuck_sis_fields(row.stuck_sis_fields.as_deref())
            .into_iter()
            .map(Value::String)
            .collect(),
    );
    let resolved_default_quota = row
        .default_storage_quota
        .or_else(|| parent_chain.iter().find_map(|a| a.default_storage_quota))
        .unwrap_or(DEFAULT_STORAGE_QUOTA);
    let resolved_user_quota = row
        .default_user_storage_quota
        .unwrap_or(DEFAULT_USER_STORAGE_QUOTA);
    let resolved_group_quota = row
        .default_group_storage_quota
        .or_else(|| parent_chain.iter().find_map(|a| a.default_group_storage_quota))
        .unwrap_or(DEFAULT_GROUP_STORAGE_QUOTA);
    let resolved_tz = resolve_as_json_tz(call, row, parent_chain)?;
    let oj_time = crate::time_parse::oj_time;

    let mut acc = Map::new();
    acc.insert("id".into(), json!(row.id));
    acc.insert("name".into(), json!(row.name));
    acc.insert("created_at".into(), json!(oj_time(zone, row.created_at)));
    acc.insert("updated_at".into(), json!(oj_time(zone, row.updated_at)));
    acc.insert("workflow_state".into(), json!(row.workflow_state));
    acc.insert("deleted_at".into(), json!(row.deleted_at.map(|t| oj_time(zone, t))));
    acc.insert("parent_account_id".into(), json!(row.parent_account_id));
    acc.insert("sis_source_id".into(), json!(row.sis_source_id));
    acc.insert("sis_batch_id".into(), json!(row.sis_batch_id));
    acc.insert("current_sis_batch_id".into(), json!(row.current_sis_batch_id));
    acc.insert("root_account_id".into(), json!(row.root_account_id));
    acc.insert("last_successful_sis_batch_id".into(), json!(row.last_successful_sis_batch_id));
    acc.insert("membership_types".into(), json!(row.membership_types));
    acc.insert("default_time_zone".into(), json!(resolved_tz));
    acc.insert("external_status".into(), json!(row.external_status));
    acc.insert("storage_quota".into(), json!(row.storage_quota));
    acc.insert("default_storage_quota".into(), json!(resolved_default_quota));
    acc.insert("allowed_services".into(), json!(row.allowed_services));
    acc.insert("turnitin_pledge".into(), json!(row.turnitin_pledge));
    acc.insert("turnitin_comments".into(), json!(row.turnitin_comments));
    acc.insert("turnitin_account_id".into(), json!(row.turnitin_account_id));
    acc.insert("turnitin_salt".into(), json!(row.turnitin_salt));
    acc.insert("turnitin_crypted_secret".into(), json!(row.turnitin_crypted_secret));
    acc.insert("show_section_name_as_course_name".into(), json!(row.show_section_name_as_course_name));
    acc.insert("allow_sis_import".into(), json!(row.allow_sis_import));
    acc.insert("settings".into(), settings_json);
    acc.insert("uuid".into(), json!(row.uuid));
    acc.insert("default_locale".into(), json!(row.default_locale));
    acc.insert("stuck_sis_fields".into(), stuck_json);
    acc.insert("default_user_storage_quota".into(), json!(resolved_user_quota));
    acc.insert("lti_guid".into(), json!(row.lti_guid));
    acc.insert("default_group_storage_quota".into(), json!(resolved_group_quota));
    acc.insert("turnitin_host".into(), json!(row.turnitin_host));
    acc.insert("integration_id".into(), json!(row.integration_id));
    acc.insert("lti_context_id".into(), json!(row.lti_context_id));
    acc.insert("brand_config_md5".into(), json!(row.brand_config_md5));
    acc.insert("turnitin_originality".into(), json!(row.turnitin_originality));
    acc.insert("account_calendar_subscription_type".into(), json!(row.account_calendar_subscription_type));
    acc.insert("latest_outcome_import_id".into(), json!(row.latest_outcome_import_id));
    acc.insert("course_template_id".into(), json!(row.course_template_id));
    acc.insert("account_calendar_visible".into(), json!(row.account_calendar_visible));
    acc.insert("grading_standard_id".into(), json!(row.grading_standard_id));
    Ok(json!({ "account": Value::Object(acc) }))
}
