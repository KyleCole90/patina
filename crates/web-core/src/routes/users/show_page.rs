//! The part of `routes::users::show_page` other areas use; the rest is in
//! rust/crates/web-users/src/routes/users/show_page.rs.

use std::collections::HashMap;
use canvas_core::yaml::Value as Yaml;
use canvas_db::courses_rows as cdb;
use canvas_db::users_rows as sdb;
use canvas_policy::Policy;
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, UserId};
use serde_json::{Map, Value, json};
use crate::routes::calendar::tz::CalTz;

pub fn esc(s: &str) -> String {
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

pub struct LoginPerms {
    pub read_sis: bool,
    pub update: bool,
    pub manage_sis: bool,
    pub delete: bool,
    pub change_password: bool,
    pub canvas_auth: bool,
    pub account_name: String,
    pub auth_type: Option<String>,
}

pub fn sso_icon(auth_type: Option<&str>) -> Option<(&'static str, &'static str)> {
    match auth_type? {
        "apple" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_apple.svg"), "Apple")),
        "canvas" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_canvas.svg"), "Canvas")),
        "clever" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_clever.svg"), "Clever")),
        "facebook" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_facebook.svg"), "Facebook")),
        "github" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_github.svg"), "GitHub")),
        "google" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_google.svg"), "Google")),
        "linkedin" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_linkedin.svg"), "LinkedIn")),
        "microsoft" => Some((include_str!("../../../../../../app/views/shared/svg/_svg_icon_microsoft.svg"), "Microsoft")),
        _ => None,
    }
}

pub fn yaml_to_json(v: &Yaml) -> Value {
    match v {
        Yaml::Nil => Value::Null,
        Yaml::Bool(b) => Value::Bool(*b),
        Yaml::Int(n) => json!(n),
        Yaml::Float(f) => json!(f),
        Yaml::Str(s) | Yaml::Symbol(s) => Value::String(s.clone()),
        Yaml::Array(arr) => Value::Array(arr.iter().map(yaml_to_json).collect()),
        Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries) => {
            let mut m = Map::new();
            for (k, val) in entries {
                let ks = match k {
                    Yaml::Str(s) | Yaml::Symbol(s) => s.clone(),
                    Yaml::Int(n) => n.to_string(),
                    _ => continue,
                };
                m.insert(ks, yaml_to_json(val));
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

/// `Account#password_policy`: default policy merged with `settings[:password_policy]`.
pub fn password_policy_json(settings_raw: Option<&str>) -> Value {
    let mut m = Map::new();
    m.insert("minimum_character_length".into(), json!("8"));
    m.insert("maximum_login_attempts".into(), json!("10"));
    if let Some(raw) = settings_raw.filter(|s| !s.trim().is_empty())
        && let Ok(Yaml::Hash(entries) | Yaml::HashWithIndifferentAccess(entries)) = canvas_core::yaml::decode(raw)
        && let Some((_, pp)) = entries.iter().find(|(k, _)| matches!(k, Yaml::Symbol(s) | Yaml::Str(s) if s == "password_policy"))
        && let Value::Object(custom) = yaml_to_json(pp)
    {
        for (k, v) in custom {
            m.insert(k, v);
        }
    }
    Value::Object(m)
}

pub fn ts(zone: &CalTz, t: Option<chrono::NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |t| json!(crate::time_parse::oj_time(zone, t)))
}

/// `pseudonyms.to_json(except: extension_exclusions)` for one login.
pub fn login_json(zone: &CalTz, p: &cdb::LoginPseudonymRow) -> Value {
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
    let uids = p
        .unique_ids
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or_else(|| json!({}));
    m.insert("unique_ids".into(), uids);
    m.insert("unique_id_normalized".into(), json!(p.unique_id_normalized));
    json!({ "pseudonym": Value::Object(m) })
}

/// The times and addresses `users/_last_login` shows of one login.
#[derive(Default)]
pub struct LoginTimes<'a> {
    pub last_request_at: Option<chrono::NaiveDateTime>,
    pub current_login_at: Option<chrono::NaiveDateTime>,
    pub current_login_ip: Option<&'a str>,
    pub last_login_at: Option<chrono::NaiveDateTime>,
    pub last_login_ip: Option<&'a str>,
}

impl<'a> LoginTimes<'a> {
    pub fn of(p: &'a cdb::LoginPseudonymRow) -> Self {
        LoginTimes {
            last_request_at: p.last_request_at,
            current_login_at: p.current_login_at,
            current_login_ip: p.current_login_ip.as_deref(),
            last_login_at: p.last_login_at,
            last_login_ip: p.last_login_ip.as_deref(),
        }
    }

    /// `UsersHelper#aggregated_login_details`.
    pub fn aggregated(logins: &'a [cdb::LoginPseudonymRow]) -> Self {
        match logins {
            [] => LoginTimes::default(),
            [p] => LoginTimes::of(p),
            _ => {
                // `max_by` keeps the first of equal maxima
                let current = logins
                    .iter()
                    .filter(|p| p.current_login_at.is_some())
                    .fold(None::<&cdb::LoginPseudonymRow>, |best, p| match best {
                        Some(b) if b.current_login_at >= p.current_login_at => Some(b),
                        _ => Some(p),
                    });
                let mut logins_at: Vec<(chrono::NaiveDateTime, Option<&str>)> = logins
                    .iter()
                    .flat_map(|p| [(p.current_login_at, p.current_login_ip.as_deref()), (p.last_login_at, p.last_login_ip.as_deref())])
                    .filter_map(|(t, ip)| t.map(|t| (t, ip)))
                    .collect();
                logins_at.sort_by_key(|(t, _)| *t);
                let last = logins_at.len().checked_sub(2).map(|i| logins_at[i]);
                LoginTimes {
                    last_request_at: logins.iter().filter_map(|p| p.last_request_at).max(),
                    current_login_at: current.and_then(|p| p.current_login_at),
                    current_login_ip: current.and_then(|p| p.current_login_ip.as_deref()),
                    last_login_at: last.map(|(t, _)| t),
                    last_login_ip: last.and_then(|(_, ip)| ip),
                }
            }
        }
    }
}

/// `users/_last_login`.
pub fn last_login_html(when: &dyn Fn(Option<chrono::NaiveDateTime>) -> String, t: &LoginTimes) -> String {
    format!(
        "<ul class=\"login_details_list\">\n<li class='login_details'>\n<span class=\"login_details_label\">Last request:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Current login:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Current login IP:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Last login:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n<li class='login_details' style=\"display: none;\">\n<span class=\"login_details_label\">Last login IP:</span>\n<span class=\"login_details_value\">{}</span>\n</li>\n</ul>\n<a href=\"#\" class=\"login_details_link\">more...</a>\n",
        esc(&when(t.last_request_at)),
        esc(&when(t.current_login_at)),
        esc(t.current_login_ip.unwrap_or("none")),
        esc(&when(t.last_login_at)),
        esc(t.last_login_ip.unwrap_or("none")),
    )
}

/// `users/_logins`, with SSO icons, other-root account links, per-login permissions and MFA reset.
#[allow(clippy::too_many_arguments)]
pub fn logins_fieldset(
    zone: &CalTz,
    when: &dyn Fn(Option<chrono::NaiveDateTime>) -> String,
    base: &str,
    default_host: &str,
    root_id: i64,
    target: i64,
    logins: &[cdb::LoginPseudonymRow],
    perms: &[LoginPerms],
    can_add: bool,
    root_manage_sis: bool,
    can_reset_mfa: bool,
) -> String {
    let mut o = String::from(
        "<fieldset\nid=\"login_information\"\nclass=\"responsive\"\n>\n<legend>\n<h4 class=\"profileHeader\">\nLogin Information\n</h4>\n</legend>\n<table class=\"ic-Table\">\n",
    );
    let rows = logins.len() + 1;
    for (p, lp) in logins.iter().zip(perms) {
        o.push_str(&format!("<tr class=\"login\" >\n<td class=\"sso-icon\" data-pseudonym-id=\"{}\">\n", p.id));
        if let Some((svg, display)) = sso_icon(lp.auth_type.as_deref()) {
            o.push_str(svg);
            if !svg.ends_with('\n') {
                o.push('\n');
            }
            o.push_str(&format!(
                "<span class=\"screenreader-only\">\nThis login is for {}\n</span>\n",
                esc(display)
            ));
        }
        o.push_str(&format!(
            "</td>\n<th class='overview' scope='row'>\n<b class='unique_id'>{}</b>\n",
            esc(&p.unique_id)
        ));
        if (p.sis_user_id.is_some() && lp.read_sis) || lp.manage_sis {
            o.push_str(&format!(
                "<div>\nSIS ID: <span id=\"sis_user_id_{id}\" class=\"sis_user_id\">{}</span>\n</div>\n<div style=\"display:none\" class=\"can_edit_sis_user_id\">{}</div>\n",
                esc(p.sis_user_id.as_deref().unwrap_or("")),
                lp.manage_sis,
                id = p.id,
            ));
        }
        if (p.integration_id.is_some() && lp.read_sis) || lp.manage_sis {
            o.push_str(&format!(
                "<div>\nIntegration ID: <span id=\"integration_id_{id}\" class=\"integration_id\">{}</span>\n</div>\n",
                esc(p.integration_id.as_deref().unwrap_or("")),
                id = p.id,
            ));
        }
        let acct_href = if p.account_id == root_id {
            format!("{base}/accounts/{}", p.account_id)
        } else {
            // `account_user_url(.., host: HostUrl.context_host(..))`: the request's protocol
            let scheme = base.split_once("://").map_or("http", |(s, _)| s);
            format!("{scheme}://{default_host}/accounts/{}/users/{target}", p.account_id)
        };
        o.push_str(&format!(
            "</th>\n<td class='account'>\n<a class=\"account_name\" href=\"{acct_href}\">{}</a>\n</td>\n<td class='details'>\n{}</td>\n",
            esc(&lp.account_name),
            if rows > 2 { last_login_html(when, &LoginTimes::of(p)) } else { String::new() },
        ));
        if lp.update {
            o.push_str(&format!(
                "<td class='links {pw} {da}'>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/{id}\" class=\"edit_pseudonym_link\" data-account-id=\"{aid}\"><i class=\"icon-edit standalone-icon\"></i></a>\n<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms/{id}\" class=\"delete_pseudonym_link\" style=\"{hide}\"><i class=\"icon-end standalone-icon\"></i></a>\n<div id=\"edit_pseudonym_mount_point\"></div>\n</td>\n",
                id = p.id,
                aid = p.account_id,
                hide = if rows <= 2 || !lp.delete { "display: none;" } else { "" },
                pw = if lp.change_password { "passwordable" } else { "" },
                da = if lp.canvas_auth { "" } else { "delegated-auth" },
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
    if can_add || can_reset_mfa {
        o.push_str("<tr class=\"add_holder\">\n<td colspan=\"5\">\n");
        if can_add {
            o.push_str(&format!(
                "<a href=\"#\" rel=\"{base}/users/{target}/pseudonyms\" data-can-manage-sis=\"{root_manage_sis}\"  class=\"add_pseudonym_link\">Add Login</a>\n<div id=\"add_pseudonym_mount_point\"></div>\n"
            ));
        }
        if can_add && can_reset_mfa {
            o.push_str(" | ");
        }
        if can_reset_mfa {
            o.push_str(&format!(
                "<a href=\"/users/{target}/mfa\" class=\"reset_mfa_link\">Reset Multi-Factor Authentication</a>\n"
            ));
        }
        o.push_str("</td>\n</tr>\n");
    }
    let mut details: Vec<Value> = logins.iter().map(|p| login_json(zone, p)).collect();
    details.push(Value::Null);
    o.push_str(&format!(
        "</table>\n<div class='inst-extension-login-information' data-extension-details=\"{}\"></div>\n</fieldset>\n",
        esc(&serde_json::to_string(&details).unwrap_or_default())
    ));
    o
}

/// `users/_logins`' per-login rights: `can_do(pseudonym, @current_user, ...)`
/// and the login's account's name and auth provider type.
pub fn login_perms(
    p: &Policy,
    logins: &[cdb::LoginPseudonymRow],
    login_accts: &HashMap<i64, sdb::ShowLoginAccount>,
    provider_types: &HashMap<i64, String>,
    target_id: i64,
    me: i64,
    u_read: bool,
) -> Vec<LoginPerms> {
    let me_id = Some(UserId(me));
    logins
        .iter()
        .map(|ps| {
            let acct_p = p.account(AccountId(ps.account_id));
            let info = login_accts.get(&ps.account_id);
            let acct_settings = Settings::parse(info.and_then(|a| a.settings.as_deref()));
            let canvas_auth = info.is_some_and(|a| a.canvas_auth);
            let auth_type = ps.authentication_provider_id.and_then(|id| provider_types.get(&id).cloned());
            let read_sis = p.grants(acct_p, me_id, "read_sis");
            let update = p.grants(acct_p, me_id, "manage_user_logins")
                && p.has_subset_of_account_permissions(UserId(target_id), me_id, AccountId(ps.account_id))
                && u_read;
            let manage_sis = p.grants(acct_p, me_id, "manage_sis") && update;
            let delete = if ps.sis_user_id.is_some() { manage_sis } else { update };
            let passwordable = auth_type.as_deref() == Some("canvas") || (auth_type.is_none() && canvas_auth);
            let change_password = passwordable
                && (target_id == me || (acct_settings.truthy("admins_can_change_passwords") && update));
            LoginPerms {
                read_sis,
                update,
                manage_sis,
                delete,
                change_password,
                canvas_auth,
                account_name: info.and_then(|a| a.name.clone()).unwrap_or_default(),
                auth_type,
            }
        })
        .collect()
}
