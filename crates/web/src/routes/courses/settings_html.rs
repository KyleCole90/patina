//! `CoursesController#settings` (`GET /courses/:id/settings` & `GET /courses/:id/details`).
//!
//! Renders the Course Settings tabbed page via `crate::page::CourseShell`,
//! matching `app/controllers/courses_controller.rb#settings` and
//! `app/views/courses/settings.html.erb`.

use std::collections::HashMap;
use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::yaml::{self, Value as YamlVal};
use canvas_db::accounts_ext_rows as aedb;
use canvas_db::courses_rows as cdb;
use canvas_db::courses_settings_rows as sdb;
use canvas_db::feature_flags::ContextRef;
use canvas_db::k5_rows as k5db;
use canvas_db::page_env_store as pedb;
use canvas_flags::{Env as FlagEnv, Target as FlagTarget};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::{
    account_inherited_bool, course_inherited_bool, insert_tutorial_js_env,
};
use crate::page::nav::{
    Crumb, TAB_ACCESSIBILITY, TAB_COURSE_PACES, TAB_DISCUSSIONS, TAB_GRADES, TAB_GROUPS, TAB_HOME, TAB_ITEM_BANKS,
    TAB_MODULES, TAB_NOTEBOOK, TAB_SCHEDULE, TAB_SETTINGS, TabId,
};
use crate::page::{self, CourseShell, LoadOpts, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

const SETTINGS_COURSE_RIGHTS: &[&str] = &[
    "read",
    "read_as_admin",
    "read_reports",
    "read_sis",
    "manage",
    "update",
    "delete",
    "manage_courses_publish",
    "manage_courses_conclude",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
    "manage_course_details",
    "manage_course_visibility",
    "manage_grades",
    "manage_grading_schemes",
    "set_grading_scheme",
    "manage_students",
    "manage_feature_flags",
    "view_feature_flags",
    "edit_course_availability",
    "allow_course_admin_actions",
    "manage_lti_add",
    "manage_lti_edit",
    "manage_lti_delete",
    "manage_nav_menu_links",
    "update_course_details",
    "update_nav",
    "reset_content",
    "add_course_template",
    "delete_course_template",
    "manage_interaction_alerts",
    "manage_sections_add",
    "manage_sections_edit",
    "manage_sections_delete",
    "read_roster",
];

const CROWDSOURCED_LOCALES: &[&str] = &["el", "fa", "he", "hu", "hy", "ko", "nn", "tr", "uk"];

const LOCALES: &[(&str, &str)] = &[
    ("id", "Bahasa Indonesia"),
    ("ms", "Bahasa Melayu"),
    ("ca", "Català"),
    ("cy", "Cymraeg"),
    ("da", "Dansk (Danmark)"),
    ("da-x-k12", "Dansk (GR/GY)"),
    ("de", "Deutsch"),
    ("en-AU", "English (Australia)"),
    ("en-CA", "English (Canada)"),
    ("en-GB", "English (United Kingdom)"),
    ("en", "English (United States)"),
    ("es-ES", "Español (España)"),
    ("es", "Español (Latinoamérica)"),
    ("fr-CA", "Français (Canada)"),
    ("fr", "Français (France)"),
    ("ga", "Gaeilge (Irish) - under development"),
    ("is", "Íslenska"),
    ("it", "Italiano"),
    ("ht", "Kreyòl Ayisyen"),
    ("hu", "Magyar"),
    ("nl", "Nederlands"),
    ("nb-x-k12", "Norsk bokmål (GS/VGS)"),
    ("nb", "Norsk bokmål (Norge)"),
    ("nn", "Norsk nynorsk"),
    ("pl", "Polski"),
    ("pt-BR", "Português (Brasil)"),
    ("pt", "Português (Portugal)"),
    ("sl", "Slovenščina"),
    ("fi", "Suomi"),
    ("sv-x-k12", "Svenska (GR/GY)"),
    ("sv", "Svenska (Sverige)"),
    ("mi", "Te reo Māori"),
    ("vi", "Tiếng Việt"),
    ("tr", "Türkçe"),
    ("el", "Ελληνικά"),
    ("ru", "Русский"),
    ("uk", "Українська"),
    ("hy", "Հայերեն"),
    ("he", "עברית"),
    ("ar", "العربية"),
    ("fa", "فارسی"),
    ("hi", "हिन्दी (Hindi)"),
    ("th", "ไทย"),
    ("ko", "한국어"),
    ("ja", "日本語"),
    ("zh-Hans", "简体中文"),
    ("zh-Hant", "繁體中文"),
];

const TIME_ZONES: &[(&str, &str, bool)] = &[
    ("Hawaii", "Hawaii (-10:00)", false),
    ("Alaska", "Alaska (-09:00/-08:00)", false),
    ("Pacific Time (US & Canada)", "Pacific Time (US & Canada) (-08:00/-07:00)", false),
    ("Arizona", "Arizona (-07:00)", false),
    ("Mountain Time (US & Canada)", "Mountain Time (US & Canada) (-07:00/-06:00)", false),
    ("Central Time (US & Canada)", "Central Time (US & Canada) (-06:00/-05:00)", false),
    ("Eastern Time (US & Canada)", "Eastern Time (US & Canada) (-05:00/-04:00)", false),
    ("Indiana (East)", "Indiana (East) (-05:00/-04:00)", false),
    ("", "-------------", true),
    ("International Date Line West", "International Date Line West (-12:00)", false),
    ("American Samoa", "American Samoa (-11:00)", false),
    ("Midway Island", "Midway Island (-11:00)", false),
    ("Rarotonga/Cook Islands", "Rarotonga/Cook Islands (-10:00/-10:00)", false),
    ("Tijuana", "Tijuana (-08:00/-07:00)", false),
    ("Mazatlan", "Mazatlan (-07:00)", false),
    ("Central America", "Central America (-06:00)", false),
    ("Chihuahua", "Chihuahua (-06:00)", false),
    ("Guadalajara", "Guadalajara (-06:00)", false),
    ("Mexico City", "Mexico City (-06:00)", false),
    ("Monterrey", "Monterrey (-06:00)", false),
    ("Saskatchewan", "Saskatchewan (-06:00)", false),
    ("Bogota", "Bogota (-05:00/-05:00)", false),
    ("Eirunepe", "Eirunepe (-05:00/-05:00)", false),
    ("Lima", "Lima (-05:00/-05:00)", false),
    ("Quito", "Quito (-05:00/-05:00)", false),
    ("Atlantic Time (Canada)", "Atlantic Time (Canada) (-04:00/-03:00)", false),
    ("Caracas", "Caracas (-04:00/-04:00)", false),
    ("Cuiaba", "Cuiaba (-04:00/-04:00)", false),
    ("Georgetown", "Georgetown (-04:00/-04:00)", false),
    ("La Paz", "La Paz (-04:00/-04:00)", false),
    ("Manaus", "Manaus (-04:00/-04:00)", false),
    ("Puerto Rico", "Puerto Rico (-04:00)", false),
    ("Santiago", "Santiago (-04:00/-03:00)", false),
    ("Newfoundland", "Newfoundland (-03:30/-02:30)", false),
    ("Asuncion", "Asuncion (-03:00/-03:00)", false),
    ("Brasilia", "Brasilia (-03:00/-03:00)", false),
    ("Buenos Aires", "Buenos Aires (-03:00/-03:00)", false),
    ("Fortaleza", "Fortaleza (-03:00/-03:00)", false),
    ("Montevideo", "Montevideo (-03:00/-03:00)", false),
    ("Greenland", "Greenland (-02:00/-01:00)", false),
    ("Mid-Atlantic", "Mid-Atlantic (-02:00/-02:00)", false),
    ("Noronha", "Noronha (-02:00/-02:00)", false),
    ("Azores", "Azores (-01:00/+00:00)", false),
    ("Cape Verde Is.", "Cape Verde Is. (-01:00/-01:00)", false),
    ("Casablanca", "Casablanca (+00:00/+00:00)", false),
    ("Dublin", "Dublin (+00:00/+01:00)", false),
    ("Edinburgh", "Edinburgh (+00:00/+01:00)", false),
    ("Lisbon", "Lisbon (+00:00/+01:00)", false),
    ("London", "London (+00:00/+01:00)", false),
    ("Monrovia", "Monrovia (+00:00)", false),
    ("UTC", "UTC (+00:00)", false),
    ("Amsterdam", "Amsterdam (+01:00/+02:00)", false),
    ("Belgrade", "Belgrade (+01:00/+02:00)", false),
    ("Berlin", "Berlin (+01:00/+02:00)", false),
    ("Bern", "Bern (+01:00/+02:00)", false),
    ("Bratislava", "Bratislava (+01:00/+02:00)", false),
    ("Brussels", "Brussels (+01:00/+02:00)", false),
    ("Budapest", "Budapest (+01:00/+02:00)", false),
    ("Copenhagen", "Copenhagen (+01:00/+02:00)", false),
    ("Ljubljana", "Ljubljana (+01:00/+02:00)", false),
    ("Madrid", "Madrid (+01:00/+02:00)", false),
    ("Paris", "Paris (+01:00/+02:00)", false),
    ("Prague", "Prague (+01:00/+02:00)", false),
    ("Rome", "Rome (+01:00/+02:00)", false),
    ("Sarajevo", "Sarajevo (+01:00/+02:00)", false),
    ("Skopje", "Skopje (+01:00/+02:00)", false),
    ("Stockholm", "Stockholm (+01:00/+02:00)", false),
    ("Vienna", "Vienna (+01:00/+02:00)", false),
    ("Warsaw", "Warsaw (+01:00/+02:00)", false),
    ("West Central Africa", "West Central Africa (+01:00)", false),
    ("Zagreb", "Zagreb (+01:00/+02:00)", false),
    ("Zurich", "Zurich (+01:00/+02:00)", false),
    ("Athens", "Athens (+02:00/+03:00)", false),
    ("Bucharest", "Bucharest (+02:00/+03:00)", false),
    ("Cairo", "Cairo (+02:00/+03:00)", false),
    ("Harare", "Harare (+02:00)", false),
    ("Helsinki", "Helsinki (+02:00/+03:00)", false),
    ("Jerusalem", "Jerusalem (+02:00/+03:00)", false),
    ("Kaliningrad", "Kaliningrad (+02:00)", false),
    ("Kyiv", "Kyiv (+02:00/+03:00)", false),
    ("Pretoria", "Pretoria (+02:00)", false),
    ("Riga", "Riga (+02:00/+03:00)", false),
    ("Sofia", "Sofia (+02:00/+03:00)", false),
    ("Tallinn", "Tallinn (+02:00/+03:00)", false),
    ("Vilnius", "Vilnius (+02:00/+03:00)", false),
    ("Baghdad", "Baghdad (+03:00/+03:00)", false),
    ("Istanbul", "Istanbul (+03:00/+03:00)", false),
    ("Kuwait", "Kuwait (+03:00/+03:00)", false),
    ("Minsk", "Minsk (+03:00/+03:00)", false),
    ("Moscow", "Moscow (+03:00)", false),
    ("Nairobi", "Nairobi (+03:00)", false),
    ("Riyadh", "Riyadh (+03:00/+03:00)", false),
    ("St. Petersburg", "St. Petersburg (+03:00)", false),
    ("Volgograd", "Volgograd (+03:00)", false),
    ("Tehran", "Tehran (+03:30/+03:30)", false),
    ("Abu Dhabi", "Abu Dhabi (+04:00/+04:00)", false),
    ("Baku", "Baku (+04:00/+04:00)", false),
    ("Muscat", "Muscat (+04:00/+04:00)", false),
    ("Samara", "Samara (+04:00/+04:00)", false),
    ("Tbilisi", "Tbilisi (+04:00/+04:00)", false),
    ("Yerevan", "Yerevan (+04:00/+04:00)", false),
    ("Kabul", "Kabul (+04:30/+04:30)", false),
    ("Almaty", "Almaty (+05:00/+05:00)", false),
    ("Astana", "Astana (+05:00/+05:00)", false),
    ("Ekaterinburg", "Ekaterinburg (+05:00/+05:00)", false),
    ("Islamabad", "Islamabad (+05:00)", false),
    ("Karachi", "Karachi (+05:00)", false),
    ("Tashkent", "Tashkent (+05:00/+05:00)", false),
    ("Chennai", "Chennai (+05:30)", false),
    ("Kolkata", "Kolkata (+05:30)", false),
    ("Mumbai", "Mumbai (+05:30)", false),
    ("New Delhi", "New Delhi (+05:30)", false),
    ("Sri Jayawardenepura", "Sri Jayawardenepura (+05:30/+05:30)", false),
    ("Kathmandu", "Kathmandu (+05:45/+05:45)", false),
    ("Dhaka", "Dhaka (+06:00/+06:00)", false),
    ("Urumqi", "Urumqi (+06:00/+06:00)", false),
    ("Rangoon", "Rangoon (+06:30/+06:30)", false),
    ("Bangkok", "Bangkok (+07:00/+07:00)", false),
    ("Hanoi", "Hanoi (+07:00/+07:00)", false),
    ("Jakarta", "Jakarta (+07:00)", false),
    ("Krasnoyarsk", "Krasnoyarsk (+07:00/+07:00)", false),
    ("Novosibirsk", "Novosibirsk (+07:00/+07:00)", false),
    ("Beijing", "Beijing (+08:00)", false),
    ("Chongqing", "Chongqing (+08:00)", false),
    ("Hong Kong", "Hong Kong (+08:00)", false),
    ("Irkutsk", "Irkutsk (+08:00/+08:00)", false),
    ("Kuala Lumpur", "Kuala Lumpur (+08:00/+08:00)", false),
    ("Perth", "Perth (+08:00)", false),
    ("Philippines", "Philippines (+08:00)", false),
    ("Singapore", "Singapore (+08:00/+08:00)", false),
    ("Taipei", "Taipei (+08:00)", false),
    ("Ulaanbaatar", "Ulaanbaatar (+08:00/+08:00)", false),
    ("Osaka", "Osaka (+09:00)", false),
    ("Sapporo", "Sapporo (+09:00)", false),
    ("Seoul", "Seoul (+09:00)", false),
    ("Tokyo", "Tokyo (+09:00)", false),
    ("Yakutsk", "Yakutsk (+09:00/+09:00)", false),
    ("Adelaide", "Adelaide (+09:30/+10:30)", false),
    ("Darwin", "Darwin (+09:30)", false),
    ("Brisbane", "Brisbane (+10:00)", false),
    ("Canberra", "Canberra (+10:00/+11:00)", false),
    ("Guam", "Guam (+10:00)", false),
    ("Hobart", "Hobart (+10:00/+11:00)", false),
    ("Melbourne", "Melbourne (+10:00/+11:00)", false),
    ("Port Moresby", "Port Moresby (+10:00/+10:00)", false),
    ("Sydney", "Sydney (+10:00/+11:00)", false),
    ("Vladivostok", "Vladivostok (+10:00/+10:00)", false),
    ("Magadan", "Magadan (+11:00/+11:00)", false),
    ("New Caledonia", "New Caledonia (+11:00/+11:00)", false),
    ("Norfolk Island", "Norfolk Island (+11:00/+12:00)", false),
    ("Solomon Is.", "Solomon Is. (+11:00/+11:00)", false),
    ("Srednekolymsk", "Srednekolymsk (+11:00/+11:00)", false),
    ("Auckland", "Auckland (+12:00/+13:00)", false),
    ("Fiji", "Fiji (+12:00/+12:00)", false),
    ("Kamchatka", "Kamchatka (+12:00/+12:00)", false),
    ("Marshall Is.", "Marshall Is. (+12:00/+12:00)", false),
    ("Wellington", "Wellington (+12:00/+13:00)", false),
    ("Chatham Is.", "Chatham Is. (+12:45/+13:45)", false),
    ("Nuku'alofa", "Nuku'alofa (+13:00/+13:00)", false),
    ("Samoa", "Samoa (+13:00/+13:00)", false),
    ("Tokelau Is.", "Tokelau Is. (+13:00/+13:00)", false),
];

const NON_CC_LICENSES: &[(&str, &str)] = &[
    ("Private (Copyrighted)", "private"),
    ("Public Domain", "public_domain"),
];

/// `Course#readable_license`: the license's label, private when unknown.
pub(crate) fn readable_license(id: &str) -> &'static str {
    NON_CC_LICENSES
        .iter()
        .chain(CC_LICENSES)
        .find(|(_, i)| *i == id)
        .map_or("Private (Copyrighted)", |(label, _)| label)
}

const CC_LICENSES: &[(&str, &str)] = &[
    ("CC Attribution", "cc_by"),
    ("CC Attribution Share Alike", "cc_by_sa"),
    ("CC Attribution Non-Commercial", "cc_by_nc"),
    ("CC Attribution Non-Commercial Share Alike", "cc_by_nc_sa"),
    ("CC Attribution No Derivatives", "cc_by_nd"),
    ("CC Attribution Non-Commercial No Derivatives", "cc_by_nc_nd"),
];

const DEFAULT_GRADING_SCHEME: &[(&str, f64)] = &[
    ("A", 0.94),
    ("A-", 0.9),
    ("B+", 0.87),
    ("B", 0.84),
    ("B-", 0.8),
    ("C+", 0.77),
    ("C", 0.74),
    ("C-", 0.7),
    ("D+", 0.67),
    ("D", 0.64),
    ("D-", 0.61),
    ("F", 0.0),
];

pub async fn course_settings(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |r| course_settings_page(r, id, headers)).await
}

fn html_escape(s: &str) -> String {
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

fn iso8601(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn format_date_long(dt: NaiveDateTime) -> String {
    dt.format("%b %-d, %Y").to_string()
}

fn format_due_time_tiny(hms: &str) -> String {
    let parts: Vec<&str> = hms.split(':').collect();
    if parts.len() < 2 {
        return hms.to_string();
    }
    let h: u32 = parts[0].parse().unwrap_or(23);
    let m: u32 = parts[1].parse().unwrap_or(59);
    let (h12, ampm) = match h {
        0 => (12, "am"),
        1..=11 => (h, "am"),
        12 => (12, "pm"),
        _ => (h - 12, "pm"),
    };
    if m == 0 {
        format!("{h12}{ampm}")
    } else {
        format!("{h12}:{m:02}{ampm}")
    }
}

/// Ruby `Float#to_s` (what `I18n.n` prints for these floats).
fn ruby_float(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e16 {
        format!("{x:.1}")
    } else {
        format!("{x}")
    }
}

/// `(x * 100).round(2)` as a Ruby float string.
fn pct_round2(v: f64) -> String {
    ruby_float(((v * 100.0) * 100.0).round() / 100.0)
}

#[allow(dead_code)]
fn format_pct(v: f64) -> String {
    let pct = (v * 10000.0).round() / 100.0;
    if (pct - pct.trunc()).abs() < 1e-6 {
        format!("{}", pct as i64)
    } else {
        format!("{pct}")
    }
}

fn account_setting_locked(chain: &[pedb::AccountSettingRow], key: &str) -> (bool, bool) {
    let mut val = false;
    let mut locked = false;
    for acc in chain {
        let s = Settings::parse(acc.settings.as_deref());
        let Some(raw) = s.get(key) else { continue };
        if raw.is_null() {
            continue;
        }
        match raw {
            yaml_rust2::Yaml::Hash(h) => {
                let v = h
                    .get(&yaml_rust2::Yaml::String("value".into()))
                    .or_else(|| h.get(&yaml_rust2::Yaml::String(":value".into())));
                let l = h
                    .get(&yaml_rust2::Yaml::String("locked".into()))
                    .or_else(|| h.get(&yaml_rust2::Yaml::String(":locked".into())))
                    .is_some_and(|x| matches!(x, yaml_rust2::Yaml::Boolean(true)));
                let parsed = match v {
                    Some(yaml_rust2::Yaml::Boolean(b)) => *b,
                    Some(yaml_rust2::Yaml::String(st)) => st == "true" || st == "1",
                    _ => false,
                };
                if l {
                    return (parsed, true);
                }
                val = parsed;
                locked = false;
            }
            yaml_rust2::Yaml::Boolean(b) => {
                val = *b;
            }
            _ => {}
        }
    }
    (val, locked)
}

async fn flag_on(
    req: &Req,
    shell: &Shell,
    ctx_ref: ContextRef,
    name: &str,
) -> Result<bool, Fallback> {
    let fenv = FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let target = FlagTarget::load(&fenv, ctx_ref)
        .await
        .map_err(crate::routes::courses::flag_error)?
        .ok_or_else(|| Fallback::after_write("feature flag target missing"))?;
    fenv.feature_enabled(&target, name)
        .await
        .map_err(crate::routes::courses::flag_error)
}

fn masked_csrf_input(req: &Req) -> String {
    if !req.ctx.csrf.protect {
        return String::new();
    }
    let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    getrandom::fill(&mut pad).expect("OS randomness");
    let tok = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
    format!(
        "<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />",
        html_escape(&tok)
    )
}

fn render_checkbox(id: &str, name: &str, checked: bool, disabled: bool, extra_class: Option<&str>) -> String {
    let chk = if checked { " checked=\"checked\"" } else { "" };
    let dis = if disabled { " disabled=\"disabled\"" } else { "" };
    let cls = extra_class
        .map(|c| format!(" class=\"{c}\""))
        .unwrap_or_default();
    let hidden_dis = if disabled { " disabled=\"disabled\"" } else { "" };
    format!(
        "<input name=\"{name}\" type=\"hidden\" value=\"0\" autocomplete=\"off\"{hidden_dis} /><input{cls} type=\"checkbox\" value=\"1\"{chk}{dis} name=\"{name}\" id=\"{id}\" />"
    )
}

fn parse_blueprint_restrictions_json(raw: Option<&str>) -> Value {
    let Some(s) = raw.filter(|t| !t.trim().is_empty()) else {
        return json!({ "content": true });
    };
    match yaml::decode(s) {
        Ok(YamlVal::Hash(entries)) | Ok(YamlVal::HashWithIndifferentAccess(entries)) => {
            let mut m = Map::new();
            for (k, v) in entries {
                let key = match k {
                    YamlVal::Symbol(s) | YamlVal::Str(s) => s,
                    _ => continue,
                };
                let b = matches!(v, YamlVal::Bool(true));
                m.insert(key, Value::Bool(b));
            }
            if m.is_empty() {
                json!({ "content": true })
            } else {
                Value::Object(m)
            }
        }
        _ => json!({ "content": true }),
    }
}

fn parse_blueprint_restrictions_by_type_json(raw: Option<&str>) -> Value {
    let Some(s) = raw.filter(|t| !t.trim().is_empty()) else {
        return json!({});
    };
    match yaml::decode(s) {
        Ok(YamlVal::Hash(entries)) | Ok(YamlVal::HashWithIndifferentAccess(entries)) => {
            let mut out = Map::new();
            for (k, v) in entries {
                let raw_type = match k {
                    YamlVal::Symbol(s) | YamlVal::Str(s) => s,
                    _ => continue,
                };
                let api_type = match raw_type.as_str() {
                    "Quizzes::Quiz" => "quiz".to_string(),
                    "Assignment" => "assignment".to_string(),
                    "Attachment" => "attachment".to_string(),
                    "DiscussionTopic" => "discussion_topic".to_string(),
                    "WikiPage" => "wiki_page".to_string(),
                    other => other.to_ascii_lowercase(),
                };
                if let YamlVal::Hash(inner) | YamlVal::HashWithIndifferentAccess(inner) = v {
                    let mut im = Map::new();
                    for (ik, iv) in inner {
                        let ikey = match ik {
                            YamlVal::Symbol(s) | YamlVal::Str(s) => s,
                            _ => continue,
                        };
                        im.insert(ikey, Value::Bool(matches!(iv, YamlVal::Bool(true))));
                    }
                    out.insert(api_type, Value::Object(im));
                }
            }
            Value::Object(out)
        }
        _ => json!({}),
    }
}

async fn course_settings_page(req: Req, raw_id: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_id)?;
    let shell = Shell::load_k5_csp(&req).await?;
    let cid = match super::page_course_id(&req, &raw_id, &headers, None).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = req.ctx.app.db.default_pool();

    // Authorize `read_as_admin` BEFORE loading sensitive details or taking fast paths
    // the course's zone shows only in its `time_zone` select and `ENV.CONTEXT_TIMEZONE`
    let opts = LoadOpts { any_root: true, k5: true, horizon: true, ..LoadOpts::default() };
    let ctx = CourseShell::load_opts(&req, &shell, cid, SETTINGS_COURSE_RIGHTS, opts).await?;
    if !ctx.can("read_as_admin") {
        // `authorized_action`, before any `js_env`
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts { js_env_from_view: true, ..Default::default() },
        )
        .await;
    }

    let course = cdb::course_by_id(pool, cid).await?.ok_or_else(|| Fallback::after_write("course row"))?;
    let elementary_enabled = ctx.elementary_enabled();
    let elementary_subject = ctx.elementary_subject();
    let elementary_homeroom = ctx.elementary_homeroom();
    let insights = flag_on(&req, &shell, ContextRef::Account(course.account_id), "intelligent_insights_modernisation").await?;
    let quiz_settings = flag_on(&req, &shell, ContextRef::Course(cid), "ams_course_integration").await?;
    let apps_tab = !elementary_homeroom
        && flag_on(&req, &shell, ContextRef::Account(course.root_account_id), "lti_apps_page_instructors").await?;
    let details_permission = flag_on(&req, &shell, ContextRef::Account(course.root_account_id), "course_navigation_and_feature_options_permissions").await?;

    let account_chain = pedb::account_chain_settings(pool, course.account_id).await?;
    let full_chain = cdb::account_chain(pool, course.account_id).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    // `@course_settings_sub_navigation_tools`: `all_tools_sorted_array(
    // exclude_admin_visibility: !read_as_admin)`, no member check
    let read_as_admin = ctx.try_can("read_as_admin").expect("in SETTINGS_RIGHTS");
    let settings_sub_nav_tools = crate::page::rce::external_tools_display_hashes(
        pool,
        &req.base_url(),
        "course_settings_sub_navigation",
        crate::page::rce::ToolContext::Course(cid),
        &account_ids,
        &[],
        |right| match right {
            "participate_as_student" => Some(true),
            "read_as_admin" => Some(read_as_admin),
            _ => None,
        },
    )
    .await?;
    let settings_sub_nav_links = super::sub_navigation::links(
        &settings_sub_nav_tools, super::sub_navigation::Placement::Settings,
    )?;

    // `Course#turnitin_enabled?`: the closest account with Turnitin credentials
    let turnitin_enabled = {
        let accounts = canvas_db::serializer_assignment_rows::accounts_turnitin_info(pool, &account_ids)
            .await?
            .into_iter()
            .map(|a| (a.id, a))
            .collect();
        canvas_serializers::assignment::account_chain_turnitin_enabled(&accounts, course.account_id)
    };

    let root_settings = account_chain
        .first()
        .map(|a| Settings::parse(a.settings.as_deref()))
        .unwrap_or_else(|| Settings::parse(None));
    let enable_alerts = root_settings.truthy("enable_alerts");
    let course_settings = Settings::parse(course.settings.as_deref());
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let base_url = req.base_url();

    // Account-level rights for `course.account` and `course.root_account`
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let mcc_from_settings = shell
        .root_settings
        .get("manually_created_courses_account_id")
        .and_then(|v| v.as_i64());
    let mcc_id = crate::routes::dashboard::page_views::find_or_create_mcc_account(
        pool,
        shell.root.id,
        shell.root.settings.as_deref(),
        mcc_from_settings,
        now,
    )
    .await?;
    let mut acct_scope_ids = vec![
        AccountId(shell.site_admin),
        AccountId(shell.root.id),
        AccountId(mcc_id),
        AccountId(course.account_id),
        AccountId(course.root_account_id),
    ];
    for a in &account_chain {
        acct_scope_ids.push(AccountId(a.id));
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: acct_scope_ids,
        courses: vec![CourseId(cid)],
        ..Default::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let acct_rights = pflags
        .settle(&fenv, |fl| {
            let p = Policy::new(&facts, fl, now);
            let a = &facts.accounts[&AccountId(course.account_id)];
            let ra = &facts.accounts[&AccountId(course.root_account_id)];
            let mcc = &facts.accounts[&AccountId(mcc_id)];
            let sa = &facts.accounts[&AccountId(shell.site_admin)];
            let chain_manage: Vec<(i64, bool)> = account_chain
                .iter()
                .map(|ar| {
                    let ok = facts
                        .accounts
                        .get(&AccountId(ar.id))
                        .is_some_and(|af| p.grants(af, Some(UserId(me)), "manage_courses_admin"));
                    (ar.id, ok)
                })
                .collect();
            (
                p.grants(a, Some(UserId(me)), "manage_courses_admin"),
                p.grants(a, Some(UserId(me)), "manage_account_settings"),
                p.grants(a, Some(UserId(me)), "manage_master_courses"),
                p.grants(a, Some(UserId(me)), "manage_storage_quotas"),
                p.grants(a, Some(UserId(me)), "read"),
                p.grants(a, Some(UserId(me)), "create_courses")
                    || p.grants(mcc, Some(UserId(me)), "create_courses"),
                p.grants(ra, Some(UserId(me)), "manage_sis"),
                p.grants(sa, Some(UserId(me)), "manage_courses_admin"),
                chain_manage,
            )
        })
        .await?;
    let (
        can_manage_courses,
        can_manage_account_settings,
        acct_can_manage_master,
        can_manage_storage_quotas,
        can_read_account,
        can_create_courses_on_acct,
        can_manage_sis,
        site_admin_can_manage_courses,
        chain_manage,
    ) = acct_rights;

    let can_edit = ctx.can(if details_permission { "manage_course_details" } else { "manage_course_content_edit" });
    let can_manage = ctx.can("manage") && can_edit;
    let can_set_grading_scheme = ctx.can("set_grading_scheme") && can_edit;
    let prevent_renaming = root_settings.truthy("prevent_course_renaming_by_teachers");
    let prevent_avail = root_settings.truthy("prevent_course_availability_editing_by_teachers");
    let can_rename_course = can_manage_courses || (can_manage && !prevent_renaming);
    let can_manage_master_courses = can_manage_courses && acct_can_manage_master;

    // `users_visible_to`: the page requires `read_as_admin`, so the level is
    // `:full` unless every live enrollment of the viewer is section-limited.
    let mut vis = canvas_db::serializer_rows::visibilities(pool, cid, me).await?;
    vis.retain(|(_, _, _, _, temporary, state)| !temporary || state.as_deref() == Some("active"));
    let visible_sections = (!vis.is_empty() && vis.iter().all(|v| v.1))
        .then(|| vis.iter().map(|v| v.0).collect::<Vec<_>>());
    let role_data = sdb::role_data(
        pool, cid, course.account_id, course.root_account_id, visible_sections.as_deref(),
    ).await?;

    let sections = sdb::sections(pool, cid).await?;
    // Moved sections only appear on the Sections tab, not in the
    // course's active section count, default or CONTEXTS.
    let active_sections = sections.iter().filter(|s| s.course_id == cid);
    let has_multiple_sections = active_sections.clone().count() > 1;
    let default_section_id = active_sections.clone()
        .find(|s| s.default_section.unwrap_or(false))
        .or_else(|| active_sections.clone().next())
        .map(|s| s.id);

    let _facts_home = cdb::course_home_facts(pool, cid, course.account_id, me, now).await?;
    let homeroom_courses: Vec<(i64, String)> = if elementary_subject && course.sis_batch_id.is_none() {
        if can_manage_courses {
            k5db::account_active_homeroom_courses(pool, course.account_id).await?
        } else {
            k5db::teacher_homeroom_courses(pool, me).await?
        }
    } else {
        vec![]
    };
    let latest_sync_progress = if elementary_subject && course.sis_batch_id.is_none() {
        k5db::latest_sync_homeroom_progress(pool, cid).await?
    } else {
        None
    };
    let mut synced_subjects: Vec<(i64, String)> = if elementary_homeroom {
        let raw = k5db::homeroom_synced_subjects(pool, cid).await?;
        let mut out = Vec::new();
        for (sid, sname, sacct) in raw {
            let schain = pedb::account_chain_settings(pool, sacct).await?;
            if account_inherited_bool(&schain, "enable_as_k5_account", false) {
                out.push((sid, sname));
            }
        }
        let names = out.iter().map(|(_, name)| name.clone()).collect::<Vec<_>>();
        let ranks = crate::routes::calendar::icu_ranks(pool, &names).await?;
        let mut ranked: Vec<_> = ranks.into_iter().zip(out).collect();
        ranked.sort_by_key(|(rank, (id, _))| (*rank, *id));
        ranked.into_iter().map(|(_, subject)| subject).collect()
    } else {
        vec![]
    };
    synced_subjects.shrink_to_fit();
    let unpublished = matches!(course.workflow_state.as_str(), "created" | "claimed");
    let unpublishable = sdb::unpublishable(pool, cid).await?;
    let show_publish_controls = ctx.can("manage_courses_publish") && (unpublished || unpublishable);

    let bp_info = sdb::blueprint_info(pool, cid).await?;
    let is_master_course = bp_info.master_template.is_some();
    let blueprint_subscription = bp_info.child_subscription.as_ref();

    let is_site_admin = sdb::has_site_admin_account_user(pool, me, shell.site_admin).await?;
    let term_info = sdb::enrollment_term(pool, course.enrollment_term_id).await?;
    let all_terms = cdb::root_account_active_terms(pool, course.root_account_id).await?;

    // Course#allows_grade_publishing_by checks the plugin's configured
    // exporter. The built-in CSV format needs no publishing pseudonym.
    let publishing_enabled = ctx.can("manage_grades")
        && aedb::find_plugin_setting(pool, "grade_export")
            .await
            .map_err(Fallback::after_write)?
            .is_some_and(|r| !r.disabled.unwrap_or(false)
                && Settings::parse(r.settings.as_deref()).str("format_type") == Some("instructure_csv"));

    // Feature flags
    let membership_service_flag = flag_on(
        &req,
        &shell,
        ContextRef::Account(course.root_account_id),
        "membership_service_for_lti_tools",
    )
    .await?;
    let archived_gs_flag = flag_on(
        &req,
        &shell,
        ContextRef::Account(shell.site_admin),
        "archived_grading_schemes",
    )
    .await?;
    let grading_scheme_updates = flag_on(
        &req,
        &shell,
        ContextRef::Account(shell.site_admin),
        "grading_scheme_updates",
    )
    .await?;
    let customizable_default_due_time = flag_on(
        &req,
        &shell,
        ContextRef::Account(shell.site_admin),
        "customizable_default_due_time",
    )
    .await?;
    let course_settings_nav_react = flag_on(
        &req,
        &shell,
        ContextRef::Account(course.root_account_id),
        "course_settings_navigation_react",
    )
    .await?;
    let msft_sync_flag = flag_on(
        &req,
        &shell,
        ContextRef::Account(course.root_account_id),
        "microsoft_group_enrollments_syncing",
    )
    .await?;
    let rqd_flag = flag_on(
        &req,
        &shell,
        ContextRef::Account(course.root_account_id),
        "restrict_quantitative_data",
    )
    .await?;
    let filter_sg_flag = flag_on(
        &req,
        &shell,
        ContextRef::Account(course.root_account_id),
        "filter_speed_grader_by_student_group",
    )
    .await?;
    let epub_export_flag = flag_on(&req, &shell, ContextRef::Course(cid), "epub_export").await?;
    let course_pace_from_acct_flag = flag_on(
        &req,
        &shell,
        ContextRef::Account(course.root_account_id),
        "course_pace_enable_from_account_setting",
    )
    .await?;
    let outcome_gb_flag = flag_on(&req, &shell, ContextRef::Course(cid), "outcome_gradebook").await?;
    let student_outcome_gb_flag = flag_on(&req, &shell, ContextRef::Course(cid), "student_outcome_gradebook").await?;
    let default_lmgb_flag = flag_on(&req, &shell, ContextRef::Course(cid), "default_to_learning_mastery_gradebook").await?;
    let javascript_csp_flag = flag_on(
        &req,
        &shell,
        ContextRef::Account(course.account_id),
        "javascript_csp",
    )
    .await?;
    let csp_chain: Vec<i64> = crate::page::csp::chain_ids(pool, course.account_id).await?;
    // `can_view_csp_settings?`: the flag and `account.csp_enabled?`
    let can_view_csp = javascript_csp_flag && crate::page::csp::account_csp(pool, &csp_chain).await?.enabled;
    let csp_policy = crate::page::csp::course_policy(pool, &shell, cid, &csp_chain).await?;

    let (rqd_acct_val, rqd_acct_locked) = account_setting_locked(&account_chain, "restrict_quantitative_data");
    // A plain (non-inheritable) course setting.
    let course_rqd = Settings::parse(course.settings.as_deref()).truthy("restrict_quantitative_data");
    let can_see_rqd = (course_rqd || rqd_acct_val) && rqd_flag;
    // `restrict_quantitative_data_setting_changeable?`
    let can_edit_rqd = rqd_flag
        && ((rqd_acct_val && !rqd_acct_locked)
            || (!course_rqd && rqd_acct_val && rqd_acct_locked)
            || (course_rqd && !rqd_acct_val));

    let (_, past_view_locked) = account_setting_locked(&account_chain, "restrict_student_past_view");
    let (_, future_view_locked) = account_setting_locked(&account_chain, "restrict_student_future_view");
    let (_, usage_rights_locked) = account_setting_locked(&account_chain, "usage_rights_required");
    let (_, cond_rel_locked) = account_setting_locked(&account_chain, "conditional_release");
    let (_, lock_ann_locked) = account_setting_locked(&account_chain, "lock_all_announcements");

    let enable_offline_web_export = account_inherited_bool(&account_chain, "enable_offline_web_export", false);
    let acct_course_paces = account_inherited_bool(&account_chain, "enable_course_paces", false);
    let course_paces_enabled = course_settings.truthy("enable_course_paces");
    let allow_assign_to_tags = account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let self_registration = matches!(
        root_settings.word("self_registration"),
        Some("all" | "observer")
    );
    let self_enrollment_allowed = super::self_enroll::allowed(
        account_chain.iter().rev().map(|a| a.settings.as_deref()), course.sis_source_id.is_some(),
    );

    let app_center_enabled = aedb::find_plugin_setting(pool, "app_center")
        .await
        .map_err(Fallback::after_write)?
        .is_some_and(|r| !r.disabled.unwrap_or(false));

    let course_gs = if let Some(gs_id) = course.grading_standard_id {
        sdb::grading_standard(pool, gs_id).await?
    } else {
        None
    };
    let default_gs_id = if course.grading_standard_id.is_some() {
        course.grading_standard_id
    } else {
        full_chain.iter().find_map(|a| a.grading_standard_id)
    };

    // Build `ALL_ROLES`
    let base_role_specs: &[(&str, &str, &str)] = &[
        ("StudentEnrollment", "Student", "Students"),
        ("TeacherEnrollment", "Teacher", "Teachers"),
        ("TaEnrollment", "TA", "TAs"),
        ("DesignerEnrollment", "Designer", "Designers"),
        ("ObserverEnrollment", "Observer", "Observers"),
    ];
    let mut all_roles_json = Vec::with_capacity(5);
    for &(name, label, plural) in base_role_specs {
        let rid = role_data.built_in_role_ids.get(name).copied().unwrap_or(0);
        let count = role_data.base_counts.get(name).copied().unwrap_or(0);
        all_roles_json.push(json!({
            "base_role_name": name,
            "name": name,
            "label": label,
            "plural_label": plural,
            "id": rid,
            "custom_roles": role_data
                .custom_roles
                .iter()
                .filter(|cr| cr.base_role_type == name)
                .map(|cr| json!({
                    "id": cr.id,
                    "base_role_name": cr.base_role_type,
                    "name": cr.name,
                    "label": cr.name,
                    "asset_string": format!("role_{}", cr.id),
                    "workflow_state": cr.workflow_state,
                    "count": cr.count,
                }))
                .collect::<Vec<_>>(),
            "count": count,
        }));
    }

    // Build `CONTEXTS`
    let term_for_course = term_info
        .as_ref()
        .filter(|t| t.sis_source_id.is_some() || t.name != "Default Term")
        .map(|t| t.name.clone());
    let course_name = course.name.as_deref().unwrap_or("");
    let course_code = course.course_code.as_deref().unwrap_or("");
    let course_available = course.workflow_state == "available";
    let mut sections_ctx_map = Map::new();
    // CONTEXTS walks course_sections in scan order. Only the tab uses
    // the name-sorted union with moved sections.
    let by_id: std::collections::HashMap<_, _> = active_sections.map(|s| (s.id, s)).collect();
    for id in sdb::active_section_ids_scan_order(pool, cid).await? {
        if visible_sections.as_ref().is_some_and(|allowed| !allowed.contains(&id)) {
            continue;
        }
        let Some(s) = by_id.get(&id) else { continue };
        sections_ctx_map.insert(
            s.id.to_string(),
            json!({
                "id": s.id,
                "name": s.name,
                "type": "section",
                "term": term_for_course,
                "state": "active",
                "parent": { "course": cid },
                "context_name": course_name,
            }),
        );
    }
    let mut courses_ctx_map = Map::new();
    courses_ctx_map.insert(
        cid.to_string(),
        json!({
            "id": cid,
            "url": format!("{base_url}/courses/{cid}"),
            "name": course_name,
            "type": "course",
            "term": term_for_course,
            "state": if course_available || unpublished { "active" } else { "inactive" },
            "available": course_available,
            "default_section_id": default_section_id,
            "allow_differentiation_tags": allow_assign_to_tags,
            "permissions": {},
        }),
    );

    let disabled_bp_msg = if is_master_course {
        ""
    } else if blueprint_subscription.is_some() {
        "Course is already associated with a blueprint"
    } else if bp_info.has_non_fake_students {
        "Cannot have a blueprint course with students"
    } else if bp_info.has_observers {
        "Cannot have a blueprint course with observers"
    } else {
        ""
    };

    let bp_restrictions = parse_blueprint_restrictions_json(
        bp_info.master_template.as_ref().and_then(|t| t.default_restrictions.as_deref()),
    );
    let bp_use_by_type = bp_info
        .master_template
        .as_ref()
        .is_some_and(|t| t.use_default_restrictions_by_type.unwrap_or(false));
    let bp_by_type = parse_blueprint_restrictions_by_type_json(
        bp_info.master_template.as_ref().and_then(|t| t.default_restrictions_by_type.as_deref()),
    );

    let cooldown: i64 = canvas_db::settings::get(pool, "msft_sync.manual_sync_cooldown")
        .await?
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(5400);

    let student_term_override = term_info.as_ref().and_then(|t| {
        if t.has_student_override {
            Some(json!({
                "start_at": t.student_override_start_at.map(iso8601),
                "end_at": t.student_override_end_at.map(iso8601),
            }))
        } else {
            None
        }
    });
    let default_term_dates = term_info.as_ref().map(|t| {
        json!({
            "start_at": t.start_at.map(iso8601),
            "end_at": t.end_at.map(iso8601),
        })
    });

    // `load_all_contexts`: `add_groups.call context.groups.active, context`
    let mut groups_ctx_map = Map::new();
    for g in cdb::course_groups_for_contexts(pool, cid).await? {
        groups_ctx_map.insert(
            g.id.to_string(),
            json!({
                "id": g.id,
                "name": g.name,
                "type": "group",
                "state": if g.workflow_state == "available" { "active" } else { "inactive" },
                "parent": { "course": cid },
                "context_name": course_name,
                "category": g.category,
                "permissions": {},
            }),
        );
    }

    // Build ENV
    let mut env = Map::new();
    env.insert("COURSE_ID".into(), json!(cid));
    env.insert("USERS_URL".into(), json!(format!("/api/v1/courses/{cid}/users")));
    env.insert("ALL_ROLES".into(), Value::Array(all_roles_json.clone()));
    env.insert("COURSE_ROOT_URL".into(), json!(format!("/courses/{cid}")));
    env.insert("SEARCH_URL".into(), json!(format!("{base_url}/search/recipients")));
    env.insert(
        "CONTEXTS".into(),
        json!({
            "courses": courses_ctx_map,
            "groups": groups_ctx_map,
            "sections": sections_ctx_map,
            "differentiation_tags": {},
        }),
    );
    env.insert(
        "USER_PARAMS".into(),
        json!({ "include": ["email", "enrollments", "locked", "observed_users"] }),
    );
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "can_manage_courses": can_manage_courses,
            "manage_grading_schemes": ctx.can("manage_grading_schemes"),
            "set_grading_scheme": ctx.can("set_grading_scheme"),
            "manage_students": ctx.can("manage_students"),
            "manage_account_settings": can_manage_account_settings,
            "manage_feature_flags": ctx.can("manage_feature_flags"),
            "manage": ctx.can("manage"),
            "edit_course_availability": ctx.can("edit_course_availability"),
            "can_allow_course_admin_actions": ctx.can("allow_course_admin_actions"),
            "add_tool_manually": ctx.can("manage_lti_add"),
            "edit_tool_manually": ctx.can("manage_lti_edit"),
            "delete_tool_manually": ctx.can("manage_lti_delete"),
            "manage_course_content_edit": ctx.can("manage_course_content_edit"),
            "manage_nav_menu_links": ctx.can("manage_nav_menu_links"),
            "manage_course_details": ctx.can("update_course_details"),
            "manage_course_navigation": ctx.can("update_nav"),
            "manage_course_feature_options": ctx.can("manage_feature_flags"),
        }),
    );
    env.insert("APP_CENTER".into(), json!({ "enabled": app_center_enabled }));
    env.insert("LTI_LAUNCH_URL".into(), json!(format!("/courses/{cid}/lti/tool_proxy_registration")));
    env.insert(
        "EXTERNAL_TOOLS_CREATE_URL".into(),
        json!(format!("{base_url}/courses/{cid}/external_tools")),
    );
    env.insert(
        "TOOL_CONFIGURATION_SHOW_URL".into(),
        json!(format!("{base_url}/api/lti/courses/{cid}/developer_keys/:developer_key_id/tool_configuration")),
    );
    env.insert(
        "MEMBERSHIP_SERVICE_FEATURE_FLAG_ENABLED".into(),
        json!(membership_service_flag),
    );
    env.insert("CONTEXT_BASE_URL".into(), json!(format!("/courses/{cid}")));
    let course_color_env = if elementary_enabled {
        course_settings
            .str("course_color")
            .filter(|s| !s.is_empty())
            .map_or(Value::Null, |s| json!(s))
    } else {
        json!(false)
    };
    env.insert("COURSE_COLOR".into(), course_color_env);
    env.insert("PUBLISHING_ENABLED".into(), json!(publishing_enabled));
    env.insert("COURSE_COLORS_ENABLED".into(), json!(elementary_enabled));
    env.insert(
        "COURSE_VISIBILITY_OPTION_DESCRIPTIONS".into(),
        json!({
            "course": "All users associated with this course",
            "institution": "All users associated with this institution",
            "public": "Anyone with the URL",
        }),
    );
    env.insert("STUDENTS_ENROLLMENT_DATES".into(), student_term_override.unwrap_or(Value::Null));
    env.insert("DEFAULT_TERM_DATES".into(), default_term_dates.unwrap_or(Value::Null));
    env.insert(
        "COURSE_DATES".into(),
        json!({
            "start_at": course.start_at.map(iso8601),
            "end_at": course.conclude_at.map(iso8601),
        }),
    );
    env.insert("RESTRICT_STUDENT_PAST_VIEW_LOCKED".into(), json!(past_view_locked));
    env.insert("RESTRICT_STUDENT_FUTURE_VIEW_LOCKED".into(), json!(future_view_locked));
    env.insert("CAN_EDIT_RESTRICT_QUANTITATIVE_DATA".into(), json!(can_edit_rqd));
    env.insert(
        "PREVENT_COURSE_AVAILABILITY_EDITING_BY_TEACHERS".into(),
        if prevent_avail { json!(true) } else { Value::Null },
    );
    env.insert("MANUAL_MSFT_SYNC_COOLDOWN".into(), json!(cooldown));
    env.insert("MSFT_SYNC_ENABLED".into(), json!(root_settings.truthy("microsoft_sync_enabled")));
    env.insert("MSFT_SYNC_CAN_BYPASS_COOLDOWN".into(), json!(is_site_admin));
    env.insert("MSFT_SYNC_MAX_ENROLLMENT_MEMBERS".into(), json!(25000));
    env.insert("MSFT_SYNC_MAX_ENROLLMENT_OWNERS".into(), json!(100));
    env.insert("COURSE_PACES_ENABLED".into(), json!(course_paces_enabled));
    env.insert("ARCHIVED_GRADING_SCHEMES_ENABLED".into(), json!(archived_gs_flag));
    env.insert("COURSE_PUBLISHED".into(), json!(course_available));
    let alerts_data: Vec<Value> = {
        let (alert_rows, crit_rows) = sdb::course_alerts(pool, cid).await?;
        let mut by_alert: HashMap<i64, Vec<Value>> = HashMap::new();
        for c in crit_rows {
            by_alert.entry(c.alert_id).or_default().push(json!({
                "id": c.id,
                "alert_id": c.alert_id,
                "criterion_type": c.criterion_type,
                "threshold": c.threshold,
            }));
        }
        let mut out = Vec::with_capacity(alert_rows.len());
        for a in alert_rows {
            let parsed = crate::api::raised::yaml(&a.recipients)?;
            // Alert#as_json resolves legacy role names against the
            // account chain. A missing role raises when Rails reads .id.
            let items = match parsed {
                YamlVal::Array(arr) => arr,
                YamlVal::Nil => vec![],
                YamlVal::Hash(h) | YamlVal::HashWithIndifferentAccess(h) => h.into_iter()
                    .map(|(key, value)| YamlVal::Array(vec![key, value])).collect(),
                _ => return Err(Fallback::RAISED),
            };
            let mut recips = Vec::with_capacity(items.len());
            for item in items {
                let value = match &item {
                    YamlVal::Str(name) => {
                        use canvas_db::accounts_roles_rows as roles;
                        let ids: Vec<_> = full_chain.iter().map(|row| row.id).collect();
                        let built_in = roles::built_in_roles(pool, course.root_account_id).await?
                            .into_iter().find(|role| role.name == *name);
                        let role = if built_in.is_some() {
                            built_in
                        } else {
                            roles::find_custom_roles_by_name(pool, &ids, name).await?.into_iter()
                                .min_by_key(|role| (role.workflow_state != "active",
                                    ids.iter().position(|id| Some(*id) == role.account_id)))
                        };
                        json!(role.filter(|role| role.is_account_role()).ok_or_else(|| {
                            Fallback::raised("NoMethodError", "undefined method 'id' for nil".to_owned())
                        })?.id)
                    }
                    YamlVal::Hash(entries) => super::settings::yaml_to_json(entries.iter().find_map(|(key, value)| {
                        matches!(key, YamlVal::Symbol(s) if s == "role_id").then_some(value)
                    })),
                    YamlVal::HashWithIndifferentAccess(_) => super::settings::yaml_to_json(item.get("role_id")),
                    YamlVal::Symbol(name) => json!(format!(":{name}")),
                    YamlVal::Nil => json!(":"),
                    _ => json!(format!(":{}", super::settings::yaml_to_json(Some(&item)))),
                };
                recips.push(value);
            }
            out.push(json!({
                "id": a.id,
                "criteria": by_alert.remove(&a.id).unwrap_or_default(),
                "recipients": recips,
                "repetition": a.repetition,
            }));
        }
        out
    };
    env.insert("ALERTS".into(), json!({ "data": alerts_data }));
    let mut remotes = Map::new();
    remotes.insert("ams".into(), json!({ "launch_url": Value::Null, "api_url": Value::Null }));
    if insights {
        let criteria = crate::routes::k5_subject::course_criteria_env(&req, &mut env, cid, course.account_id).await?;
        remotes.insert("canvas_course_criteria".into(), criteria["canvas_course_criteria"].clone());
    }
    if grading_scheme_updates {
        env.insert("COURSE_DEFAULT_GRADING_SCHEME_ID".into(), json!(default_gs_id));
    }
    insert_tutorial_js_env(&mut env, pool, &fenv, &shell, true, ctx.can("manage")).await?;
    env.insert("IS_MASTER_COURSE".into(), json!(is_master_course));
    env.insert("DISABLED_BLUEPRINT_MESSAGE".into(), json!(disabled_bp_msg));
    env.insert("BLUEPRINT_RESTRICTIONS".into(), bp_restrictions);
    env.insert("USE_BLUEPRINT_RESTRICTIONS_BY_OBJECT_TYPE".into(), json!(bp_use_by_type));
    env.insert("BLUEPRINT_RESTRICTIONS_BY_OBJECT_TYPE".into(), bp_by_type);
    if can_manage {
        env.insert("crowdsourced_locales".into(), json!(CROWDSOURCED_LOCALES));
    }

    // Build sortable_tabs if user can update course navigation
    let can_update = ctx.can("update");
    let mut sortable_tabs_json: Vec<Value> = Vec::new();
    if can_update && !elementary_homeroom {
        if elementary_subject {
            // tools saved in `tab_configuration` keep their saved position and flag
            if ctx.tabs().iter().any(|t| t.external)
                && course.tab_configuration.as_deref().is_some_and(|c| c.contains("context_external_tool"))
            {
                return Err(Fallback("courses#settings configured external tool nav tab"));
            }
            let disabled_msg = "Tab disabled, won't appear in subject navigation";
            // `Course#tabs_available(user, for_reordering: true, course_subject_tabs: true)`
            let mut defaults: Vec<(i64, &'static str, &'static str, &'static str, Option<&'static str>)> = vec![
                (TAB_HOME, "Home", "home", "course_path", None),
                (TAB_SCHEDULE, "Schedule", "schedule", "course_path", None),
                (TAB_MODULES, "Modules", "modules", "course_context_modules_path", None),
                (TAB_GRADES, "Grades", "grades", "course_grades_path", None),
                (TAB_GROUPS, "Groups", "groups", "course_groups_path", None),
            ];
            let can_content_any = ctx.can("manage_course_content_add")
                || ctx.can("manage_course_content_edit")
                || ctx.can("manage_course_content_delete");
            if course_paces_enabled && can_content_any {
                if let Some(pos) = defaults.iter().position(|t| t.0 == TAB_MODULES) {
                    defaults.insert(pos + 1, (TAB_COURSE_PACES, "Course Pacing", "course_paces", "course_course_pacing_path", None));
                }
            }
            if ctx.tabs().iter().any(|t| t.id == TabId::Builtin(TAB_ACCESSIBILITY)) {
                defaults.push((TAB_ACCESSIBILITY, "Accessibility", "accessibility", "course_accessibility_index_path", None));
            }
            if ctx.tabs().iter().any(|t| t.id == TabId::Builtin(TAB_NOTEBOOK)) {
                defaults.push((TAB_NOTEBOOK, "Notebook", "notebook", "course_notebook_path", Some("members")));
            }
            // Parse saved `tab_configuration` order & hidden flags
            let mut cfg_entries: Vec<(i64, Option<bool>)> = Vec::new();
            if let Some(raw_cfg) = course.tab_configuration.as_deref().filter(|s| !s.trim().is_empty()) {
                if let Ok(YamlVal::Array(items)) = yaml::decode(raw_cfg) {
                    for item in items {
                        if let YamlVal::Hash(entries) | YamlVal::HashWithIndifferentAccess(entries) = item {
                            let mut id_val: Option<i64> = None;
                            let mut hidden_val: Option<bool> = None;
                            for (k, v) in entries {
                                match k {
                                    YamlVal::Symbol(s) | YamlVal::Str(s) if s == "id" => {
                                        if let YamlVal::Int(i) = v {
                                            id_val = Some(i);
                                        }
                                    }
                                    YamlVal::Symbol(s) | YamlVal::Str(s) if s == "hidden" => {
                                        if let YamlVal::Bool(b) = v {
                                            hidden_val = Some(b);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            if let Some(id) = id_val {
                                cfg_entries.push((id, hidden_val));
                            }
                        }
                    }
                }
            }
            let mut ordered: Vec<(i64, &'static str, &'static str, &'static str, Option<&'static str>, Option<bool>, bool)> = Vec::new();
            for (cid_tab, hid) in &cfg_entries {
                if let Some(pos) = defaults.iter().position(|t| t.0 == *cid_tab) {
                    let (id, lbl, cls, href, vis) = defaults.remove(pos);
                    ordered.push((id, lbl, cls, href, vis, *hid, true));
                }
            }
            if let Some(pos) = defaults.iter().position(|t| t.0 == TAB_SCHEDULE)
                && !ordered.is_empty()
            {
                let (id, lbl, cls, href, vis) = defaults.remove(pos);
                ordered.insert(1, (id, lbl, cls, href, vis, None, false));
            }
            for (id, lbl, cls, href, vis) in defaults {
                ordered.push((id, lbl, cls, href, vis, None, false));
            }
            for (id, lbl, cls, href, vis, hid, from_cfg) in ordered {
                let mut obj = Map::new();
                if from_cfg {
                    obj.insert("id".into(), json!(id.to_string()));
                    if let Some(h) = hid {
                        obj.insert("hidden".into(), json!(h));
                    }
                    obj.insert("label".into(), json!(lbl));
                    obj.insert("href".into(), json!(href));
                    obj.insert("css_class".into(), json!(cls));
                    obj.insert("args".into(), Value::Null);
                    obj.insert("visibility".into(), vis.map_or(Value::Null, |v| json!(v)));
                    obj.insert("external".into(), Value::Null);
                    obj.insert("icon".into(), Value::Null);
                } else {
                    obj.insert("id".into(), json!(id.to_string()));
                    obj.insert("label".into(), json!(lbl));
                    obj.insert("css_class".into(), json!(cls));
                    obj.insert("href".into(), json!(href));
                    if let Some(v) = vis {
                        obj.insert("visibility".into(), json!(v));
                    }
                }
                obj.insert("disabled_message".into(), json!(disabled_msg));
                sortable_tabs_json.push(Value::Object(obj));
            }
            // `course_subject_tabs`: tools go to the bottom (Groups stays put
            // when reordering)
            for t in ctx.tabs().iter().filter(|t| t.external) {
                sortable_tabs_json.push(tool_tab_json(t, cid, disabled_msg));
            }
        } else {
            // only a K-5 course (handled above) has no reordering tabs
            let raw_tabs = ctx.reorder_tabs().unwrap_or(&[]);
            // `NavMenuLinkTabs.course_tabs`: course links have `link_context_type` "course"
            let course_links: std::collections::HashSet<i64> = if raw_tabs.iter().any(|t| matches!(t.id, TabId::NavMenuLink(_))) {
                canvas_db::courses_self_enroll::course_nav_menu_links(pool, cid, &account_ids)
                    .await?
                    .into_iter()
                    .filter_map(|(id, _, _, course)| course.then_some(id))
                    .collect()
            } else {
                Default::default()
            };
            let first_reorder_tab = sortable_tabs_json.len();
            let cfg_items = match course.tab_configuration.as_deref().filter(|c| !c.trim().is_empty()) {
                Some(raw) => match yaml::decode(raw).map_err(crate::api::raised::yaml_err)? {
                    YamlVal::Array(items) => items,
                    _ => Vec::new(),
                },
                None => Vec::new(),
            };
            for t in raw_tabs {
                if t.id == TabId::Builtin(TAB_SETTINGS) {
                    continue;
                }
                let disabled_msg = if t.external {
                    "Page disabled, won't appear in navigation"
                } else if matches!(t.id, TabId::Builtin(TAB_GRADES) | TabId::Builtin(TAB_DISCUSSIONS)) {
                    "This page can't be disabled, only hidden"
                } else {
                    "Page disabled, will redirect to course home page"
                };
                // Rails serializes the raw `tabs_available` hashes: the route
                // helper name as `href`, plus `icon`, `visibility`, `hidden_unused`.
                if let TabId::NavMenuLink(link) = t.id {
                    let id = format!("nav_menu_link_{link}");
                    let kind = if course_links.contains(&link) { "course" } else { "account" };
                    // `NavMenuLinkTabs.make_tab`
                    let mut obj = Map::new();
                    obj.insert("href".into(), json!("nav_menu_link_url"));
                    obj.insert("args".into(), json!([t.href]));
                    obj.insert("id".into(), json!(id));
                    obj.insert("label".into(), json!(t.label));
                    obj.insert("external".into(), json!(true));
                    obj.insert("css_class".into(), json!(t.css_class));
                    obj.insert("target".into(), json!("_blank"));
                    obj.insert("link_context_type".into(), json!(kind));
                    obj.insert("disabled_message".into(), json!(disabled_msg));
                    sortable_tabs_json.push(Value::Object(obj));
                    continue;
                }
                let TabId::Builtin(n) = t.id else {
                    sortable_tabs_json.push(tool_tab_json(t, cid, disabled_msg));
                    continue;
                };
                if n == TAB_ITEM_BANKS {
                    // `override_item_banks_tab`: the tool's tab without `args`
                    let href = if t.href.ends_with("/item_banks") { "course_item_banks_path" } else { "course_new_quizzes_banks_path" };
                    let mut obj = Map::new();
                    obj.insert("id".into(), json!(n.to_string()));
                    obj.insert("label".into(), json!(t.label));
                    obj.insert("css_class".into(), json!(t.css_class));
                    obj.insert("visibility".into(), t.visibility.as_ref().map_or(Value::Null, |v| json!(v)));
                    obj.insert("href".into(), json!(href));
                    obj.insert("external".into(), json!(false));
                    obj.insert("hidden".into(), json!(t.hidden));
                    if t.target.as_deref() == Some("_blank") {
                        obj.insert("target".into(), json!("_blank"));
                    }
                    obj.insert("disabled_message".into(), json!(disabled_msg));
                    sortable_tabs_json.push(Value::Object(obj));
                    continue;
                }
                let (href_name, icon) = match n {
                    0 => ("course_path", None),
                    14 => ("course_announcements_path", Some("icon-announcement")),
                    3 => ("course_assignments_path", Some("icon-assignment")),
                    8 => ("course_discussion_topics_path", Some("icon-discussion")),
                    5 => ("course_grades_path", None),
                    6 => ("course_users_path", None),
                    2 => ("course_wiki_path", None),
                    11 => ("course_files_path", Some("icon-folder")),
                    1 => ("syllabus_course_assignments_path", None),
                    15 => ("course_outcomes_path", None),
                    18 => ("course_rubrics_path", None),
                    4 => ("course_quizzes_path", None),
                    10 => ("course_context_modules_path", None),
                    25 => ("course_ai_experiences_path", None),
                    12 => ("course_conferences_path", None),
                    16 => ("course_collaborations_path", None),
                    17 => ("course_lti_collaborations_path", None),
                    20 => ("course_course_pacing_path", None),
                    21 => ("course_search_path", None),
                    22 => ("course_accessibility_index_path", None),
                    24 => ("course_youtube_migration_path", None),
                    26 => ("course_notebook_path", None),
                    // TAB_SETTINGS is skipped above; Schedule and Groups are K-5 only
                    _ => unreachable!("course tab {n} outside K-5 reordering"),
                };
                let mut obj = Map::new();
                obj.insert("id".into(), json!(n.to_string()));
                obj.insert("label".into(), json!(t.label));
                obj.insert("css_class".into(), json!(t.css_class));
                obj.insert("href".into(), json!(href_name));
                if let Some(icon) = icon {
                    obj.insert("icon".into(), json!(icon));
                }
                if let Some(v) = &t.visibility {
                    obj.insert("visibility".into(), json!(v));
                }
                if t.hidden {
                    obj.insert("hidden".into(), json!(true));
                }
                if t.unused {
                    obj.insert("hidden_unused".into(), json!(true));
                }
                if t.id == TabId::Builtin(TAB_HOME) {
                    obj.insert("immovable".into(), json!(true));
                }
                obj.insert("disabled_message".into(), json!(disabled_msg));
                sortable_tabs_json.push(Value::Object(obj));
            }
            for tab in &mut sortable_tabs_json[first_reorder_tab..] {
                if let Value::Object(obj) = tab {
                    if let Some(merged) = merge_saved_entry(&cfg_items, obj)? {
                        *obj = merged;
                    }
                }
            }
        }
        if course_settings_nav_react {
            env.insert(
                "COURSE_SETTINGS_NAVIGATION_TABS".into(),
                Value::Array(sortable_tabs_json.clone()),
            );
        }
    }

    // Build sidebar HTML (`courses/_settings_sidebar`)
    let csrf = masked_csrf_input(&req);
    let mut right = String::new();
    if let Some(sub) = blueprint_subscription {
        let _ = write!(
            right,
            "<script>\n  function gotoBlueprintInfo() {{\n    let path = window.location.pathname;\n    if (path.lastIndexOf('/') === path.length - 1) {{\n      path = path.substr(0, path.length-1);\n    }} else {{\n      path = path + '/';\n    }}\n    const shabang = '#!/blueprint/blueprint_subscriptions/{}/{}';\n    window.location.replace(path + shabang);\n  }}\n</script>\n",
            sub.id,
            sub.last_migration_id.map(|m| m.to_string()).unwrap_or_default()
        );
    }
    right.push_str("<div>\n");
    if show_publish_controls {
        right.push_str(
            "  <div id=\"course_status\">\n    <h4>\n      Course Status\n    </h4>\n    <div class=\"course_publish_button\" id=\"course_publish_button\"></div>\n  </div>\n",
        );
    }
    right.push_str(&settings_sub_nav_links);
    if ctx.can("read_reports") {
        let _ = write!(
            right,
            "  <a class=\" Button Button--link Button--link--has-divider Button--course-settings\" href=\"/courses/{cid}/statistics\"><i class=\"icon-stats\"></i>Course Statistics</a>\n"
        );
    }
    if ctx.can("read") {
        let _ = write!(
            right,
            "  <a class=\"Button Button--link Button--link--has-divider Button--course-settings\" id=\"course_calendar_link\" href=\"{base_url}/calendar?include_contexts=course_{cid}\"><i class=\"icon-calendar-day\"></i>Course Calendar</a>\n"
        );
    }
    if ctx.can("manage_courses_conclude") {
        if course.workflow_state == "completed" {
            let _ = write!(
                right,
                "  <form action=\"/courses/{cid}/unconclude\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf}<button class=\"Button Button--link Button--link--has-divider Button--course-settings\" type=\"submit\"><i class=\"icon-add\"></i>Un-Conclude Course</button></form>\n"
            );
        } else {
            let _ = write!(
                right,
                "  <a class=\"Button Button--link Button--link--has-divider Button--course-settings\" href=\"/courses/{cid}/confirm_action?event=conclude\"><i class=\"icon-lock\"></i>Conclude this Course</a>\n"
            );
        }
    }
    if ctx.can("delete") && course.workflow_state != "deleted" {
        let _ = write!(
            right,
            "  <a class=\"Button Button--link Button--link--has-divider Button--course-settings\" href=\"/courses/{cid}/confirm_action?event=delete\"><i class=\"icon-trash\"></i>Delete this Course</a>\n"
        );
    }
    if ctx.can("read") && can_create_courses_on_acct {
        let _ = write!(
            right,
            "  <a class=\"Button Button--link Button--link--has-divider Button--course-settings copy_course_link\" href=\"/courses/{cid}/copy\"><i class=\"icon-copy-course\"></i>Copy this Course</a>\n"
        );
    }
    if ctx.can("manage_course_content_add") {
        let _ = write!(
            right,
            "  <a class=\"Button Button--link Button--link--has-divider Button--course-settings import_content\" href=\"/courses/{cid}/content_migrations\"><i class=\"icon-upload\"></i>Import Course Content</a>\n"
        );
    }
    if ctx.can("read") {
        let _ = write!(
            right,
            "  <a class=\"Button Button--link Button--link--has-divider Button--course-settings\" href=\"/courses/{cid}/content_exports\"><i class=\"icon-download\"></i>Export Course Content</a>\n"
        );
    }
    if ctx.can("reset_content") && !is_master_course {
        let _ = write!(
            right,
            "  <a class=\" Button Button--link Button--link--has-divider Button--course-settings reset_course_content_button\" href=\"/courses/{cid}/reset\"><i class=\"icon-reset\"></i>Reset Course Content</a>\n  <div style='display:none;' id=\"reset_course_content_dialog\">\n    <p>Resetting course content will permanently delete all associated assignments, discussions, quizzes, modules, rubrics, pages, files, learning outcomes, question banks, collaborations, conferences, or any other content. This action is irreversible, and the data <em>cannot</em> be recovered. Are you sure you wish to continue?</p>\n    <form class=\"edit_course\" id=\"edit_course_{cid}\" action=\"/courses/{cid}/reset\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf}<div class=\"button-container\"><button type=\"button\" class=\"btn cancel_button\">Cancel</button><button type=\"submit\" class=\"btn btn-danger submit_button\">Reset Course Content</button></div></form>\n  </div>\n"
        );
    }
    let can_content_any = ctx.can("manage_course_content_add")
        || ctx.can("manage_course_content_edit")
        || ctx.can("manage_course_content_delete");
    if can_content_any {
        let _ = write!(
            right,
            "  <a class=\"Button Button--link Button--link--has-divider Button--course-settings validator_link\" href=\"/courses/{cid}/link_validator\"><i class=\"icon-link\"></i>Validate Links in Content</a>\n"
        );
        if blueprint_subscription.is_some() {
            right.push_str(
                "  <a onclick=\"gotoBlueprintInfo()\" class=\"Button Button--link Button--link--has-divider Button--course-settings blueprint_information_button\" href=\"#\"><i class=\"icon-blueprint\"></i>Blueprint Information</a>\n",
            );
        }
    }
    right.push_str("  <table class=\"summary\">\n    <caption>\n      <h3>Current Users</h3>\n    </caption>\n    <tbody>\n");
    for &(name, _, plural) in base_role_specs {
        let cnt = role_data.base_counts.get(name).copied().unwrap_or(0);
        let disp = if cnt == 0 { "None".to_string() } else { cnt.to_string() };
        let _ = write!(
            right,
            "      <tr>\n        <th>{plural}:</th>\n        <td>{disp}</td>\n      </tr>\n"
        );
        // `skip_custom_role?`: inactive with nobody in it
        for cr in role_data.custom_roles.iter().filter(|cr| cr.base_role_type == name) {
            if cr.count == 0 && cr.workflow_state == "inactive" {
                continue;
            }
            let inactive = if cr.workflow_state == "inactive" { " (inactive)" } else { "" };
            let disp = if cr.count == 0 { "None".to_string() } else { cr.count.to_string() };
            let _ = write!(
                right,
                "        <tr>\n          <th>\n            {}{inactive}:\n          </th>\n          <td>{disp}</td>\n        </tr>\n",
                html_escape(&cr.name)
            );
        }
    }
    right.push_str("    </tbody>\n  </table>\n");
    if insights {
        right.push_str(r#"<div class="course-criteria">
          <h3>Course Criteria</h3>
          <div id="criteria-mount"></div>
        </div>
"#);
    }
    right.push_str("</div>\n");

    // Build tabs array for SettingsTabs React mount
    let mut tabs_props = vec![
        json!({ "id": "details", "title": "Course Details", "contentMount": "tab-details-mount" }),
        json!({ "id": "sections", "title": "Sections", "contentMount": "tab-sections-mount" }),
    ];
    if can_update && !elementary_homeroom {
        tabs_props.push(json!({ "id": "navigation", "title": "Navigation", "contentMount": "tab-navigation-mount" }));
    }
    if !elementary_homeroom {
        tabs_props.push(json!({ "id": "tools", "title": "Apps", "contentMount": "tab-tools-mount" }));
    }
    if apps_tab {
        tabs_props.push(json!({ "id": "apps", "title": "Apps (New)", "contentMount": "tab-apps-mount" }));
    }
    if publishing_enabled {
        tabs_props.push(json!({ "id": "grade-publishing", "title": "Grade Syncing", "contentMount": "tab-grade-publishing-mount" }));
    }
    let show_alerts_tab = enable_alerts && ctx.can("manage_interaction_alerts");
    if show_alerts_tab {
        tabs_props.push(json!({ "id": "alerts", "title": "Alerts", "contentMount": "tab-alerts-mount" }));
    }
    if ctx.can("view_feature_flags") && !elementary_homeroom {
        tabs_props.push(json!({ "id": "features", "title": "Feature Options", "contentMount": "tab-features-mount" }));
    }
    if can_update && msft_sync_flag {
        tabs_props.push(json!({ "id": "integrations", "title": "Integrations", "contentMount": "tab-integrations-mount" }));
    }
    if quiz_settings {
        tabs_props.push(json!({ "id": "quiz_settings", "title": "Quiz Settings", "contentMount": "tab-quiz-settings-mount" }));
    }
    if insights {
        tabs_props.push(json!({ "id": "criteria", "title": "Course Criteria", "contentMount": "tab-criteria-mount" }));
    }
    let tabs_props_json = serde_json::to_string(&json!({ "tabs": tabs_props })).unwrap_or_default();

    // Build main `#content`
    let mut content = String::with_capacity(16_384);
    let _ = write!(
        content,
        "<div id=\"course_settings_tabs_mount\" data-component=\"SettingsTabs\" data-props=\"{}\"></div>\n",
        html_escape(&tabs_props_json)
    );
    content.push_str("<div id=\"course_details_tabs\" style=\"display: none;\">\n<h1 class=\"screenreader-only\">Course Settings</h1>\n  <div id=\"tab-details-mount\">\n    <h2>\n      Course Details\n");
    if !show_publish_controls {
        if unpublished {
            content.push_str("      <span id='course-status' class='published-status unpublished pull-right'>Course is Unpublished <i class=\"icon-unpublished\"></i></span>\n");
        } else if unpublishable {
            content.push_str("      <span data-tooltip title=\"\" id='course-status' class='published-status published pull-right'>Course is Published <i class=\"icon-publish icon-Solid\"></i></span>\n");
        } else {
            content.push_str("      <span data-tooltip title=\"You cannot unpublish this course if there are graded student submissions\" id='course-status' class='published-status published pull-right'>Course is Published <i class=\"icon-publish icon-Solid\"></i></span>\n");
        }
    }
    content.push_str("    </h2>\n");
    let _ = write!(
        content,
        "    <form id=\"course_reload_form\" action=\"/courses/{cid}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" />{csrf}<input type=\"hidden\" name=\"for_reload\" id=\"for_reload\" value=\"true\" autocomplete=\"off\" /><input type=\"hidden\" name=\"continue_to\" id=\"continue_to\" value=\"{base_url}/courses/{cid}/settings\" autocomplete=\"off\" /></form>\n"
    );

    let form_dis = if can_manage { "" } else { " disabled=\"disabled\"" };
    let _ = write!(
        content,
        "    <form class=\"formtable\" id=\"course_form\"{form_dis} action=\"/courses/{cid}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"patch\" autocomplete=\"off\" />{csrf}\n    <div class=\"coursesettings\">\n"
    );
    if elementary_enabled {
        content.push_str(
            "      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_card_image\">Card Image:</label></div>\n        <div><div class=\"CourseImageSelector__Container\"></div></div>\n      </div>\n      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_banner_image\">Wide Banner Image:</label><p class=\"form-label-info\">The image will be cropped to a 5:1 aspect ratio</p></div>\n        <div><div id=\"course_banner_image_selector_container\"></div></div>\n      </div>\n      <div class=\"form-row\">\n        <div class=\"form-label nobr\"><label for=\"course_course_color\">Color:</label></div>\n        <div><div id=\"course_color_picker_container\"></div></div>\n      </div>\n",
        );
    } else {
        content.push_str(
            "      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_image\">Image:</label></div>\n        <div><div class=\"CourseImageSelector__Container\"></div></div>\n      </div>\n",
        );
    }
    // Name
    let esc_name = html_escape(course_name);
    let esc_code = html_escape(course_code);
    content.push_str("      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_name\">Name:</label></div>\n        <div>");
    if can_rename_course {
        let _ = write!(content, "<input class=\"course_form\" maxlength=\"255\" size=\"255\" type=\"text\" value=\"{esc_name}\" name=\"course[name]\" id=\"course_name\" />");
    } else {
        let _ = write!(content, "<span id=\"course_name\">{esc_name}</span>");
    }
    content.push_str("</div>\n      </div>\n");
    // Course Code
    content.push_str("      <div class=\"form-row\">\n        <div class=\"form-label nobr\"><label for=\"course_course_code\">Course Code:</label></div>\n        <div>");
    if can_rename_course {
        let _ = write!(content, "<input maxlength=\"255\" size=\"255\" type=\"text\" value=\"{esc_code}\" name=\"course[course_code]\" id=\"course_course_code\" />");
    } else {
        let _ = write!(content, "<span id=\"course_course_code\">{esc_code}</span>");
    }
    content.push_str("</div>\n      </div>\n");
    // Friendly Name (K-5)
    if elementary_enabled {
        let friendly_val = course_settings.str("alt_name").filter(|s| !s.is_empty());
        content.push_str("      <div class=\"form-row friendly-name-row\">\n        <div class=\"form-label nobr\"><label for=\"course_friendly_name\">Friendly Name:</label></div>\n        <div class=\"tall-row\">");
        if can_manage {
            let val_attr = friendly_val
                .map(|v| format!(" value=\"{}\"", html_escape(v)))
                .unwrap_or_default();
            let _ = write!(content, "<input maxlength=\"255\" size=\"255\" type=\"text\"{val_attr} name=\"course[friendly_name]\" id=\"course_friendly_name\" />");
        } else {
            let _ = write!(content, "<span id=\"course_friendly_name\">{}</span>", html_escape(friendly_val.unwrap_or("")));
        }
        content.push_str("<div class=\"aside palign\">If provided, this name will be used in preference to the course&#39;s actual name on the dashboard and in notifications.</div></div>\n      </div>\n");
    }
    // Blueprint Course
    content.push_str("      <div class=\"form-row\">\n        <div class=\"form-label nobr\"><label for=\"course_blueprint_course\">Blueprint Course:</label></div>\n        <div class=\"nobr\">");
    if let Some(sub) = blueprint_subscription {
        let mname = html_escape(&sub.master_course_name);
        let _ = write!(
            content,
            "<a href=\"{base_url}/courses/{}\">{mname}</a> (courses/{})",
            sub.master_course_id, sub.master_course_id
        );
    } else if can_manage_master_courses {
        content.push_str("<div id=\"blueprint_menu\"></div>");
    } else {
        let _ = write!(
            content,
            "<span id=\"course_blueprint\">{}</span>",
            if is_master_course { "Yes" } else { "No" }
        );
    }
    content.push_str("</div>\n      </div>\n");
    // Course Template
    let template_editable = if course.template {
        !cdb::course_is_templated_in_any_account(pool, cid).await? && ctx.can("delete_course_template")
    } else {
        !cdb::course_has_active_enrollments(pool, cid).await? && ctx.can("add_course_template")
    };
    let _ = write!(
        content,
        "      <div class=\"form-row\">\n        <div class=\"form-label nobr\"><label for=\"course_course_template\">Course Template:</label></div>\n        <div class=\"nobr\"><div id=\"course_template_details\" data-is-editable={template_editable} %>></div></div>\n      </div>\n"
    );
    // Time Zone
    // `Course#time_zone`: its own, else its root account's
    let course_root_tz = if course.root_account_id == shell.root.id {
        shell.root.default_time_zone.clone()
    } else {
        canvas_db::accounts::layout(pool, course.root_account_id).await?.and_then(|r| r.default_time_zone)
    };
    let eff_tz = course
        .time_zone
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| course_root_tz.as_deref().filter(|s| !s.is_empty()))
        .unwrap_or("UTC");
    content.push_str("      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_time_zone\">Time Zone:</label></div>\n        <div>");
    if can_manage {
        content.push_str("<select name=\"course[time_zone]\" id=\"course_time_zone\">");
        // `time_zone_attribute` reads back `rails_preferred_zone`
        let selected = crate::time_parse::account_zone_name(Some(eff_tz));
        for &(val, label, is_sep) in TIME_ZONES {
            if is_sep {
                content.push_str("<option value=\"\" disabled=\"disabled\">-------------</option>");
            } else {
                let sel = if selected.as_deref() == Some(val) { "selected=\"selected\" " } else { "" };
                let _ = write!(
                    content,
                    "<option {sel}value=\"{}\">{}</option>",
                    html_escape(val),
                    html_escape(label)
                );
            }
        }
        content.push_str("</select>");
    } else {
        let tz_name = crate::time_parse::account_zone_name(Some(eff_tz)).unwrap_or_else(|| eff_tz.to_string());
        let _ = write!(content, "{}", html_escape(&tz_name));
    }
    content.push_str("</div>\n      </div>\n");
    // SIS ID
    if (course.sis_source_id.is_some() && ctx.can("read_sis")) || can_manage_sis {
        let esc_sis = html_escape(course.sis_source_id.as_deref().unwrap_or(""));
        content.push_str("      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_sis_source_id\">SIS ID:</label></div>\n        <div style=\"word-wrap: break-word;\">");
        if can_manage && can_manage_sis {
            let value_attr = if course.sis_source_id.is_some() { format!(" value=\"{esc_sis}\"") } else { String::new() };
            let _ = write!(content, "<input title=\"SIS ID\"{value_attr} type=\"text\" name=\"course[sis_source_id]\" id=\"course_sis_source_id\" />");
        } else {
            let _ = write!(content, "<span id=\"course_sis_source_id\">{esc_sis}</span>");
        }
        content.push_str("</div>\n      </div>\n");
    }
    // Root account (for site admins)
    if is_site_admin {
        let root_name = full_chain
            .last()
            .and_then(|a| a.name.as_deref())
            .unwrap_or("");
        let _ = write!(
            content,
            "      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_root_account\">Root Account:</label></div>\n        <div><a id=\"course_root_account\" href=\"{base_url}/accounts/{}\">{}</a></div>\n      </div>\n",
            course.root_account_id,
            html_escape(root_name)
        );
    }
    // Subaccount
    content.push_str("      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_account_id\">Subaccount:</label></div>\n        <div>");
    let mut rendered_subacct_select = false;
    if can_manage {
        // `account_chain` is root-first; Rails iterates `account_chain.reverse` (wait: root first in Rails account_chain.reverse -> root to leaf)
        for &(aid, ok) in &chain_manage {
            if ok {
                let tree = sdb::subaccount_tree(pool, aid).await?;
                let limit = canvas_db::settings::get(pool, "course_settings_sub_account_dropdown_limit").await?
                    .and_then(|raw| raw.parse::<usize>().ok()).unwrap_or(500);
                let lookup = aid == course.root_account_id && tree.len() > limit;
                let mut horizon = std::collections::HashSet::new();
                if tree.iter().any(|row| row.has_horizon_setting)
                    || full_chain.iter().any(|a| a.settings.as_deref().is_some_and(|s| s.contains("horizon_account")))
                {
                    for row in tree.iter().filter(|row| !lookup || row.id == aid) {
                        let chain = cdb::account_chain(pool, row.id).await?;
                        if super::settings::resolve_inherited_bool(&chain, "horizon_account", false)?.0
                            && flag_on(&req, &shell, ContextRef::Account(row.id), "horizon_course_setting").await?
                        {
                            horizon.insert(row.id);
                        }
                    }
                }
                if lookup {
                    let account = full_chain.first().and_then(|a| a.name.as_deref()).unwrap_or("");
                    let _ = write!(content, concat!(
                        "<a href=\"/accounts/{}/sub_accounts.json?include_self=1\" id=\"course_account_id_url\" style=\"display: none;\">&nbsp;</a>\n",
                        "                  <input type=\"hidden\" name=\"course[account_id]\" id=\"course_account_id\" value=\"{}\"/>\n",
                        "                  <input type=\"text\" name=\"account[name]\" id=\"course_account_id_lookup\" value=\"{}\" style=\"width: 150px;\" data-is-horizon=\"{}\"/>"
                    ), aid, course.account_id, html_escape(account), horizon.contains(&aid));
                    rendered_subacct_select = true;
                } else {
                    content.push_str("<select name=\"course[account_id]\" id=\"course_account_id\">");
                    let mut by_parent: HashMap<Option<i64>, Vec<&sdb::SubaccountTreeRow>> = HashMap::new();
                    for row in &tree {
                        by_parent.entry(row.parent_account_id).or_default().push(row);
                    }
                    fn emit_opts(
                        out: &mut String,
                        by_parent: &HashMap<Option<i64>, Vec<&sdb::SubaccountTreeRow>>,
                        node: &sdb::SubaccountTreeRow,
                        depth: usize,
                        selected_id: i64,
                        horizon: &std::collections::HashSet<i64>,
                    ) {
                        let indent = "&nbsp;&nbsp;".repeat(depth);
                        let sel = if node.id == selected_id { " selected" } else { "" };
                        let _ = write!(
                            out,
                            "<option value=\"{}\"{sel} data-is-horizon=\"{}\">{indent}{}</option>",
                            node.id,
                            horizon.contains(&node.id),
                            html_escape(&node.name)
                        );
                        if let Some(children) = by_parent.get(&Some(node.id)) {
                            for ch in children {
                                emit_opts(out, by_parent, ch, depth + 1, selected_id, horizon);
                            }
                        }
                    }
                    if let Some(root_node) = tree.iter().find(|r| r.id == aid) {
                        emit_opts(&mut content, &by_parent, root_node, 0, course.account_id, &horizon);
                    }
                    content.push_str("</select>");
                    rendered_subacct_select = true;
                }
                break;
            }
        }
    }
    if !rendered_subacct_select {
        let acct_name = full_chain
            .first()
            .and_then(|a| a.name.as_deref())
            .unwrap_or("");
        let _ = write!(content, "<span id=\"course_account_id\">");
        if can_read_account {
            let _ = write!(content, "<a href=\"{base_url}/accounts/{}\">{}</a>", course.account_id, html_escape(acct_name));
        } else {
            let _ = write!(content, "{}", html_escape(acct_name));
        }
        content.push_str("</span>");
    }
    content.push_str("</div>\n      </div>\n");
    // Enrollments sync (K-5 subject / homeroom)
    if (elementary_subject && course.sis_batch_id.is_none())
        || (elementary_homeroom && !synced_subjects.is_empty())
    {
        content.push_str("      <div class=\"form-row\">\n        <div class=\"form-label nobr\"><label for=\"course_enrollments_from_homeroom\">Enrollments:</label></div>\n        <div class=\"tall-row\">");
        if elementary_subject && course.sis_batch_id.is_none() {
            let _ = write!(
                content,
                "<div class=\"nobr\">{}<label for=\"course_sync_enrollments_from_homeroom\">Sync enrollments and subject start/end dates from homeroom</label><br/></div><div class=\"sync_enrollments_from_homeroom_select\">",
                render_checkbox(
                    "course_sync_enrollments_from_homeroom",
                    "course[sync_enrollments_from_homeroom]",
                    course.sync_enrollments_from_homeroom,
                    !can_manage || course.homeroom_course,
                    Some("sync_enrollments_from_homeroom_checkbox"),
                )
            );
            if can_manage {
                content.push_str("<select name=\"course[homeroom_course_id]\" id=\"course_homeroom_course_id\">");
                for (hid, hname) in &homeroom_courses {
                    let sel = if course.homeroom_course_id == Some(*hid) {
                        " selected=\"selected\""
                    } else {
                        ""
                    };
                    let _ = write!(content, "<option{sel} value=\"{hid}\">{}</option>", html_escape(hname));
                }
                content.push_str("</select>");
            } else if let Some((_, hname)) = course
                .homeroom_course_id
                .and_then(|hid| homeroom_courses.iter().find(|(id, _)| *id == hid))
            {
                let _ = write!(content, "{}", html_escape(hname));
            }
            content.push_str("<div class=\"aside palign\">");
            if let Some((pid, ref pstate, pupd)) = latest_sync_progress {
                if pstate == "completed" {
                    let dt_str = pupd.format("%B %e, %Y at %l:%M %p").to_string();
                    let _ = write!(content, "Last synced: {dt_str}");
                } else if matches!(pstate.as_str(), "queued" | "running") {
                    let loader_img = page::assets::get()
                        .ok()
                        .and_then(|a| a.url_for("images/ajax-loader-small.gif"))
                        .unwrap_or_else(|| "/images/ajax-loader-small.gif".into());
                    let _ = write!(
                        content,
                        "<span class=\"sync_enrollments_from_homeroom_progress\" data-url=\"{base_url}/api/v1/progress/{pid}\"><img class=\"status_loader\" alt=\"Loading\" src=\"{loader_img}\" /> Sync in progress</span>"
                    );
                }
            }
            content.push_str("</div></div>");
        } else if elementary_homeroom && !synced_subjects.is_empty() {
            content.push_str("<div class=\"palign\">This homeroom syncs enrollments and subject start/end dates to: ");
            for (idx, (sid, sname)) in synced_subjects.iter().enumerate() {
                if idx > 0 {
                    content.push_str(", ");
                }
                let _ = write!(
                    content,
                    "<a href=\"{base_url}/courses/{sid}\">{}</a>",
                    html_escape(sname)
                );
            }
            content.push_str("</div>");
        }
        content.push_str("</div>\n      </div>\n");
    }
    // Term
    content.push_str("      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_enrollment_term_id\">Term:</label></div>\n        <div>");
    if can_manage && can_manage_courses {
        content.push_str("<select name=\"course[enrollment_term_id]\" id=\"course_enrollment_term_id\">");
        for (tid, tname, _) in &all_terms {
            let sel = if *tid == course.enrollment_term_id { " selected" } else { "" };
            let _ = write!(content, "<option value=\"{tid}\"{sel}>{}</option>", html_escape(tname));
        }
        content.push_str("</select>");
    } else {
        let tname = term_info.as_ref().map(|t| t.name.as_str()).unwrap_or("Default Term");
        let _ = write!(content, "<span id=\"course_enrollment_term_id\">{}</span>", html_escape(tname));
    }
    content.push_str("</div>\n      </div>\n");
    // Participation (React container + hidden inputs)
    let value_attr = |v: Option<String>| v.map(|v| format!(" value=\"{v}\"")).unwrap_or_default();
    // `TimeWithZone#iso8601` in `Time.zone`
    let zone = shell.zone()?;
    let start_iso = value_attr(course.start_at.map(|t| crate::page::env_helpers::iso8601_in(&zone, t)));
    let end_iso = value_attr(course.conclude_at.map(|t| crate::page::env_helpers::iso8601_in(&zone, t)));
    let restrict_dates = value_attr(course.restrict_enrollments_to_course_dates.map(|b| b.to_string()));
    let restrict_past = course_inherited_bool(course.settings.as_deref(), &account_chain, "restrict_student_past_view", false);
    let restrict_future = course_inherited_bool(course.settings.as_deref(), &account_chain, "restrict_student_future_view", false);
    let _ = write!(
        content,
        concat!(
            "      <div class=\"form-row course-participation-row\">\n",
            "        <div class=\"form-label\"><label for=\"availability_options_container\"><label for=\"course_participation_id\">Participation:</label></label></div>\n",
            "        <div class=\"nobr\">\n",
            "          <div id=\"availability_options_container\"></div>\n",
            "          <input{start_iso} autocomplete=\"off\" type=\"hidden\" name=\"course[start_at]\" id=\"course_start_at\" />\n",
            "          <input{end_iso} autocomplete=\"off\" type=\"hidden\" name=\"course[conclude_at]\" id=\"course_conclude_at\" />\n",
            "          <input autocomplete=\"off\" type=\"hidden\"{restrict_dates} name=\"course[restrict_enrollments_to_course_dates]\" id=\"course_restrict_enrollments_to_course_dates\" />\n",
            "          <input autocomplete=\"off\" type=\"hidden\" value=\"{restrict_past}\" name=\"course[restrict_student_past_view]\" id=\"course_restrict_student_past_view\" />\n",
            "          <input autocomplete=\"off\" type=\"hidden\" value=\"{restrict_future}\" name=\"course[restrict_student_future_view]\" id=\"course_restrict_student_future_view\" />\n",
            "        </div>\n",
            "      </div>\n",
        ),
        start_iso = start_iso,
        end_iso = end_iso,
        restrict_dates = restrict_dates,
        restrict_past = restrict_past,
        restrict_future = restrict_future,
    );
    if can_see_rqd {
        let _ = write!(
            content,
            "      <div class=\"form-row course-quantitative-data-row\">\n        <div class=\"form-label\"><label for=\"restrict_quantitative_data_options\"><label for=\"course_restrict_quantitative_data\">Quantitative Data Options:</label></label></div>\n        <div class=\"nobr\"><div id=\"restrict_quantitative_data_options_container\"></div><input autocomplete=\"off\" type=\"hidden\" value=\"{course_rqd}\" name=\"course[restrict_quantitative_data]\" id=\"course_restrict_quantitative_data\" /></div>\n      </div>\n"
        );
    }
    // Default due time
    let inherited_due = account_chain
        .iter()
        .rev()
        .find_map(|a| Settings::parse(a.settings.as_deref()).word("default_due_time").map(str::to_string))
        .unwrap_or_else(|| "23:59:59".to_string());
    let course_due = course_settings.word("default_due_time").map(str::to_string);
    content.push_str("      <div class=\"form-row language-row\">\n        <div class=\"form-label\"><label for=\"course_default_due_time\">Default due time:</label></div>\n        <div class=\"tall-row\">");
    if customizable_default_due_time {
        let ddt = course_due.as_deref().unwrap_or(&inherited_due);
        let _ = write!(content, "<div id=\"default_due_time_container\" data-default-due-time={} style=\"width: 350px\"></div>", html_escape(ddt));
    } else {
        let dis = if can_manage { "" } else { " disabled=\"disabled\"" };
        let selected_key = course_due.as_deref().unwrap_or("inherit");
        let _ = write!(content, "<select aria-describedby=\"due-time-description\"{dis} name=\"course[default_due_time]\" id=\"course_default_due_time\">");
        let sel_inh = if selected_key == "inherit" { " selected=\"selected\"" } else { "" };
        let _ = write!(content, "<option{sel_inh} value=\"inherit\">Account default ({})</option>", format_due_time_tiny(&inherited_due));
        for h in 1..=23 {
            let val = format!("{h:02}:00:00");
            let sel = if selected_key == val { " selected=\"selected\"" } else { "" };
            let _ = write!(content, "<option{sel} value=\"{val}\">{}</option>", format_due_time_tiny(&val));
        }
        let sel_m = if selected_key == "23:59:59" { " selected=\"selected\"" } else { "" };
        let _ = write!(content, "<option{sel_m} value=\"23:59:59\">11:59pm</option></select>");
    }
    content.push_str("<div class=\"aside palign\" id=\"due-time-description\">This influences the user interface for setting due dates. It does not change the time due for any existing assignments.</div></div>\n      </div>\n");

    // Language
    let no_lang = "Not set (user-configurable, defaults to English (United States))";
    content.push_str("      <div class=\"form-row language-row\">\n        <div class=\"form-label\"><label for=\"course_locale\">Language:</label></div>\n        <div class=\"tall-row\">");
    if can_manage {
        content.push_str("<div><select class=\"locale\" aria-describedby=\"language-description\" name=\"course[locale]\" id=\"course_locale\">");
        let sel_none = "";
        let _ = write!(content, "<option{sel_none} value=\"\">{no_lang}</option>");
        for &(code, label) in LOCALES {
            let sel = if course.locale.as_deref() == Some(code) { " selected=\"selected\"" } else { "" };
            let _ = write!(content, "<option{sel} value=\"{code}\">{}</option>", html_escape(label));
        }
        content.push_str("</select><i style=\"display: none;\" class=\"locale-warning icon-warning\" data-tooltip='{\"tooltipClass\":\"popover\", \"position\":\"right\"}' data-html-tooltip-title=\"<div class='popover-title'>Crowdsourced Language</div><div class='popover-content'><p>\n    The language you have selected was translated via crowdsourcing.\n    Instructure has not reviewed or verified the accuracy of the translation, and accepts no responsibility for your use of this language setting. Please use at your own discretion.</p></div>\">\n</i></div><div class=\"aside palign\" id=\"language-description\">This will override any user/system language preferences. This is only recommended for foreign language courses</div>");
    } else {
        let lbl = course
            .locale
            .as_deref()
            .and_then(|c| LOCALES.iter().find(|(k, _)| *k == c).map(|(_, l)| *l))
            .unwrap_or(no_lang);
        let _ = write!(content, "{}", html_escape(lbl));
    }
    content.push_str("</div>\n      </div>\n");

    // File Storage (`Course#storage_quota_mb` uses `1.decimal_megabytes = 1_000_000`)
    let quota_bytes = course.storage_quota.unwrap_or(500_000_000);
    let quota_mb = quota_bytes / 1_000_000;
    content.push_str("      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_storage_quota_mb\">File Storage:</label></div>\n        <div>");
    if can_manage && can_manage_storage_quotas {
        let _ = write!(content, "<input style=\"width: 50px;\" title=\"megabytes\" value=\"{quota_mb}\" type=\"text\" name=\"course[storage_quota_mb]\" id=\"course_storage_quota_mb\" />");
    } else {
        let _ = write!(content, "{quota_mb}");
    }
    content.push_str(" megabytes</div>\n");
    if turnitin_enabled {
        let disabled = if can_manage { "" } else { " disabled=\"disabled\"" };
        let _ = write!(
            content,
            "      </div><div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_turnitin_comments\">Turnitin Comments:</label></div>\n        <div class=\"nobr\">\n          <span class=\"aside\">these comments will be shown to students when submitting a Turnitin-enabled assignment</span>\n          <br/>\n          <textarea style=\"width: 90%; height: 50px;\"{disabled} name=\"course[turnitin_comments]\" id=\"course_turnitin_comments\">\n{}</textarea>\n        </div>\n",
            html_escape(course.turnitin_comments.as_deref().unwrap_or(""))
        );
    }
    content.push_str("      </div>\n");

    // Large Course SpeedGrader filter
    if filter_sg_flag {
        let chk = course_settings.truthy("filter_speed_grader_by_student_group");
        let _ = write!(
            content,
            "      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_large_course\">Large Course:</label></div>\n        <div id=\"course_large_course\">{}<label for=\"course_filter_speed_grader_by_student_group\">Launch SpeedGrader Filtered by Student Group</label></div>\n      </div>\n",
            render_checkbox("course_filter_speed_grader_by_student_group", "course[filter_speed_grader_by_student_group]", chk, !can_manage, None)
        );
    }

    // Grading Scheme
    let gs_enabled = course.grading_standard_id.is_some()
        || course_settings.truthy("grading_standard_enabled");
    content.push_str("      <div class=\"form-row\" style=\"align-items:start;\">\n        <div class=\"form-label\"><label for=\"course_grading_scheme\">Grading Scheme:</label></div>\n        <div id=\"course_grading_scheme\">\n          <div class=\"checkbox-flex-container\">");
    content.push_str(&render_checkbox(
        "course_course_grading_standard_enabled",
        "course[course_grading_standard_enabled]",
        gs_enabled,
        !can_set_grading_scheme,
        Some("grading_standard_checkbox"),
    ));
    content.push_str("<label for=\"course_course_grading_standard_enabled\">Enable course grading scheme</label></div>\n");
    if grading_scheme_updates {
        let gs_val = default_gs_id.map(|i| i.to_string()).unwrap_or_default();
        let _ = write!(
            content,
            "          <input type=\"hidden\" name=\"course[grading_standard_id]\" id=\"grading_standard_id\" value=\"{gs_val}\" />\n          <div id=\"grading_scheme_selector\" class=\"grading_scheme_selector\"></div>\n"
        );
    } else {
        let link_text = if gs_enabled { "view grading scheme" } else { "set grading scheme" };
        let _ = write!(
            content,
            "          <div class=\"grading_standard_link\" style=\"margin-left: 20px;\"><a href=\"#\" class=\"edit_letter_grades_link\">{link_text}</a></div>\n"
        );
    }
    content.push_str("        </div>\n      </div>\n");

    // License
    let cur_lic = course.license.as_deref().unwrap_or("");
    content.push_str("      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_license\">License:</label></div>\n        <div colspan=\"3\">");
    if can_manage {
        content.push_str("<select name=\"course[license]\" id=\"course_license\">");
        for &(lbl, id) in NON_CC_LICENSES {
            let sel = if cur_lic == id { " selected=\"selected\"" } else { "" };
            let _ = write!(content, "<option{sel} value=\"{id}\">{lbl}</option>");
        }
        content.push_str("<optgroup label=\"Creative Commons Licenses\">");
        for &(lbl, id) in CC_LICENSES {
            let sel = if cur_lic == id { " selected=\"selected\"" } else { "" };
            let _ = write!(content, "<option{sel} value=\"{id}\">{lbl}</option>");
        }
        content.push_str("</optgroup></select><span id=\"license_mount\"></span>");
    } else {
        let lbl = NON_CC_LICENSES
            .iter()
            .chain(CC_LICENSES.iter())
            .find(|(_, id)| *id == cur_lic)
            .map(|(l, _)| *l)
            .unwrap_or("Private (Copyrighted)");
        content.push_str(lbl);
    }
    content.push_str("</div>\n      </div>\n");

    // File Copyright (usage_rights_required)
    let urr = course_inherited_bool(course.settings.as_deref(), &account_chain, "usage_rights_required", false);
    let _ = write!(
        content,
        "      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_usage_rights_required\">File Copyright:</label></div>\n        <div id=\"usage_rights_required\" class=\"checkbox-flex-container\">{}<label for=\"course_usage_rights_required\">Copyright and license information must be provided for files before they are published.</label></div>\n      </div>\n",
        render_checkbox("course_usage_rights_required", "course[usage_rights_required]", urr, !can_manage || usage_rights_locked, None)
    );

    // Visibility
    let is_pub = course.is_public.unwrap_or(false);
    let is_pub_auth = course_settings.truthy("is_public_to_auth_users");
    let pub_syl = course_settings.get("public_syllabus").map(|_| course_settings.truthy("public_syllabus")).unwrap_or(is_pub);
    let pub_syl_auth = course_settings.get("public_syllabus_to_auth").map(|_| course_settings.truthy("public_syllabus_to_auth")).unwrap_or(is_pub_auth);
    let vis_val = if is_pub {
        "public"
    } else if is_pub_auth {
        "institution"
    } else {
        "course"
    };
    let syl_vis = if pub_syl {
        "public"
    } else if pub_syl_auth {
        "institution"
    } else {
        "course"
    };
    let files_vis = course_settings.word("files_visibility").unwrap_or(vis_val);
    let custom_vis = syl_vis != vis_val || files_vis != vis_val;
    let indexed = course.indexed.unwrap_or(false);
    let vis_opts: &[(&str, &str)] = &[
        ("course", "Course"),
        ("institution", "Institution"),
        ("public", "Public"),
    ];
    content.push_str("      <div class=\"form-row course-visibility-row\">\n        <div class=\"form-label\"><label for=\"course_visibility\">Visibility:</label></div>\n        <div colspan=\"3\" id=\"course_visibility\">");
    if can_manage && ctx.can("manage_course_visibility") {
        content.push_str("<span><select aria-label=\"Course Visibility Options\" name=\"course[course_visibility]\" id=\"course_course_visibility\">");
        for &(id, lbl) in vis_opts {
            let sel = if vis_val == id { " selected=\"selected\"" } else { "" };
            let _ = write!(content, "<option{sel} value=\"{id}\">{lbl}</option>");
        }
        content.push_str("</select><span id=\"visibility_mount\"></span></span><div class=\"panel-border\">");
        content.push_str(&render_checkbox("course_custom_course_visibility", "course[custom_course_visibility]", custom_vis, false, None));
        content.push_str("<label for=\"course_custom_course_visibility\">Customize</label><div id=\"customize_course_visibility\">");
        content.push_str("<label class=\"syllabus-visibility\" for=\"course_syllabus_visibility_option\">Syllabus</label><select aria-label=\" Visibility Options\" data-flexibility=\"looser\" name=\"course[syllabus_visibility_option]\">");
        for &(id, lbl) in vis_opts {
            let sel = if syl_vis == id { " selected=\"selected\"" } else { "" };
            let _ = write!(content, "<option{sel} value=\"{id}\">{lbl}</option>");
        }
        content.push_str("</select><label class=\"files-visibility\" for=\"course_files_visibility_option\">Files</label><select aria-label=\" Visibility Options\" data-flexibility=\"any\" name=\"course[files_visibility_option]\">");
        for &(id, lbl) in vis_opts {
            let sel = if files_vis == id { " selected=\"selected\"" } else { "" };
            let _ = write!(content, "<option{sel} value=\"{id}\">{lbl}</option>");
        }
        content.push_str("</select></div></div><br/><div class=\"public_options checkbox-flex-container\">");
        content.push_str(&render_checkbox("course_indexed", "course[indexed]", indexed, false, None));
        content.push_str("<label for=\"course_indexed\">Include this course in the public course index</label></div>");
    } else {
        let msg = if vis_val == "course" {
            "If you need to make your course public please contact your administrator/support."
        } else {
            "Contact your administrator if you need to change course visibility."
        };
        let lbl = vis_opts.iter().find(|(id, _)| *id == vis_val).map(|(_, l)| *l).unwrap_or("Course");
        let _ = write!(
            content,
            "<div>{msg}</div><span><select disabled=\"disabled\" aria-label=\"Course Visibility Options\" name=\"course[course_visibility]\" id=\"course_course_visibility\"><option selected=\"selected\" value=\"{vis_val}\">{lbl}</option></select><span id=\"visibility_mount\"></span></span><div class=\"public_options checkbox-flex-container\">{}<label for=\"course_indexed\">Include this course in the public course index</label></div>",
            render_checkbox("course_indexed", "course[indexed]", indexed, true, None)
        );
    }
    content.push_str("</div>\n      </div>\n");

    // Format
    let cur_fmt = course_settings.word("course_format").unwrap_or("");
    let fmt_opts = &[
        ("", "Not Set"),
        ("on_campus", "On-Campus"),
        ("online", "Online"),
        ("blended", "Blended"),
    ];
    content.push_str("      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_course_format\">Format:</label></div>\n        <div>");
    if can_manage {
        content.push_str("<select name=\"course[course_format]\" id=\"course_course_format\">");
        for &(val, lbl) in fmt_opts {
            let sel = if cur_fmt == val { " selected=\"selected\"" } else { "" };
            let _ = write!(content, "<option{sel} value=\"{val}\">{lbl}</option>");
        }
        content.push_str("</select>");
    } else {
        let lbl = fmt_opts.iter().find(|(v, _)| *v == cur_fmt).map(|(_, l)| *l).unwrap_or("Not Set");
        content.push_str(lbl);
    }
    content.push_str("</div>\n      </div>\n");

    // Mastery Paths (conditional_release)
    let cond_rel = course_inherited_bool(course.settings.as_deref(), &account_chain, "conditional_release", false);
    let _ = write!(
        content,
        "      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"conditional_release\">Mastery Paths:</label></div>\n        <div id=\"conditional_release\"><div class=\"checkbox-flex-container\">{}<label for=\"course_conditional_release\">Enable individual learning paths for students based on assessment</label></div><div id=\"conditional_release_caution_text\" class=\"aside palign caution-text\"><i class='icon-warning-borderless'></i><div><p>Disabling the Mastery Paths feature will release configured assignments and content to all students. If the feature is re-enabled, these assignments will need to be configured for Mastery Paths again.</p></div></div></div>\n      </div>\n",
        render_checkbox("course_conditional_release", "course[conditional_release]", cond_rel, !can_manage || cond_rel_locked, Some("conditional_release_checkbox"))
    );

    if epub_export_flag && !enable_offline_web_export {
        let org_epub = course_settings.truthy("organize_epub_by_content_type");
        let _ = write!(
            content,
            "      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_epub_export\">Epub Export:</label></div>\n        <div colspan=\"3\" id=\"epub_export\"><div class=\"checkbox-flex-container\">{}<label for=\"course_organize_epub_by_content_type\">Organize epub by content type (default is by module).</label></div></div>\n      </div>\n",
            render_checkbox("course_organize_epub_by_content_type", "course[organize_epub_by_content_type]", org_epub, !can_manage, None)
        );
    }
    if enable_offline_web_export {
        let off_exp = course_inherited_bool(course.settings.as_deref(), &account_chain, "enable_offline_web_export", false);
        let _ = write!(
            content,
            "      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_offline_export\">Offline Course:</label></div>\n        <div colspan=\"3\" id=\"offline_web_export\"><div class=\"checkbox-flex-container\">{}<label for=\"course_enable_offline_web_export\">Allow course content to be downloaded and viewed offline</label></div></div>\n      </div>\n",
            render_checkbox("course_enable_offline_web_export", "course[enable_offline_web_export]", off_exp, !can_manage, None)
        );
    }
    if elementary_enabled {
        let _ = write!(
            content,
            "      <div class=\"form-row\">\n        <div class=\"form-label nobr\"><label for=\"course_homeroom_course_header\">Homeroom Course:</label></div>\n        <div class=\"nobr\">{}<label for=\"course_homeroom_course\">Enable as homeroom course</label><a class=\"icon-question disabled-warning\" id=\"homeroom_disabled_tooltip\" data-tooltip title= \"Homeroom Course cannot be used with Course Pacing\"></a><br/></div>\n      </div>\n",
            render_checkbox(
                "course_homeroom_course",
                "course[homeroom_course]",
                course.homeroom_course,
                !can_manage || course_paces_enabled,
                None,
            )
        );
    }
    if !course_pace_from_acct_flag || acct_course_paces || course_paces_enabled {
        let _ = write!(
            content,
            "      <div class=\"form-row course-paces-row\">\n        <div class=\"form-label nobr\"><label for=\"course_course_paces\">Course Pacing:</label></div>\n        <div class=\"tall-row\"><div class=\"nobr\">{}<label for=\"course_enable_course_paces\">Enable Course Pacing</label><a class=\"icon-question disabled-warning\" id=\"pacing_disabled_tooltip\" data-tooltip title= \"Course Pacing cannot be used with Homeroom Course\"></a><br/></div></div>\n      </div>\n",
            render_checkbox("course_enable_course_paces", "course[enable_course_paces]", course_paces_enabled, !can_manage || course.homeroom_course, None)
        );
    }

    // Description
    let desc_dis = if can_manage { "" } else { " disabled=\"disabled\"" };
    let esc_desc = html_escape(course.public_description.as_deref().unwrap_or(""));
    let _ = write!(
        content,
        "      <div class=\"form-row\">\n        <div class=\"form-label\"><label for=\"course_public_description\">Description:</label></div>\n        <div colspan=\"3\"><textarea style=\"height: 100px;\"{desc_dis} name=\"course[public_description]\" id=\"course_public_description\">{esc_desc}</textarea></div>\n      </div>\n"
    );

    // More options
    let root_self_reg = sdb::root_self_registration(pool, course.root_account_id).await?;
    // `enroll_url(@context.self_enrollment_code || '{{ self_enrollment_code }}')`
    let self_enrolling = course.self_enrollment.unwrap_or(false);
    let generated = if self_enrolling && self_enrollment_allowed && course.self_enrollment_code.is_none() {
        super::self_enroll::generate_code(pool).await?
    } else {
        None
    };
    let raw_code = course.self_enrollment_code.as_deref().or(generated.as_deref()).unwrap_or("{{ self_enrollment_code }}");
    let mut enroll_code = String::with_capacity(raw_code.len());
    for b in raw_code.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            enroll_code.push(b as char);
        } else {
            let _ = write!(enroll_code, "%{b:02X}");
        }
    }
    let message_style = if self_enrolling && self_enrollment_allowed && !is_master_course { "" } else { "display: none;" };
    if root_self_reg {
        let esc_code = html_escape(raw_code);
        let _ = write!(
            content,
            "      <div class=\"form-row\">\n        <div></div>\n        <div colspan=\"3\">\n          <span class=\"self_enrollment_message\" style=\"{message_style}\">This course has enabled open enrollment. Students can\nself-enroll in the course once you share with them this URL:\n<b>{base_url}/enroll/{enroll_code}</b>. Alternatively, they can sign up at <b>{base_url}/register</b> and\nuse the following join code: <b>{esc_code}</b>\n</span>\n"
        );
    } else {
        let _ = write!(
            content,
            "      <div class=\"form-row\">\n        <div></div>\n        <div colspan=\"3\">\n          <span class=\"self_enrollment_message\" style=\"{message_style}\">This course has enabled open enrollment. Students can\nself-enroll in the course once you share with them this URL:\n<b>{base_url}/enroll/{enroll_code}</b>\n</span>\n"
        );
    }
    if !elementary_homeroom {
        content.push_str("          <div class=\"course_form_more_options\" style=\"padding-left: 20px;\">\n");
        if self_enrollment_allowed {
            let open_enr = course.open_enrollment.unwrap_or(false);
            let se_lbl = if self_registration {
                "Let students self-enroll by sharing with them a secret URL or code"
            } else {
                "Let students self-enroll by sharing with them a secret URL"
            };
            let _ = write!(
                content,
                "            <div class=\"checkbox-flex-container\">{}<label for=\"course_self_enrollment\">{se_lbl}</label></div><br/>\n            <div class=\"open_enrollment_holder checkbox-flex-container\" style=\"display: none;\">{}<label for=\"course_open_enrollment\">Add a &quot;Join this Course&quot; link to the course home page</label><br/></div>\n",
                render_checkbox("course_self_enrollment", "course[self_enrollment]", self_enrolling, !can_manage, Some("self_enrollment_checkbox")),
                render_checkbox("course_open_enrollment", "course[open_enrollment]", open_enr, !can_manage, None),
            );
        }
        if !elementary_subject {
            let show_ann = course.show_announcements_on_home_page.unwrap_or(false);
            let ann_limit = course.home_page_announcement_limit.unwrap_or(3);
            let _ = write!(
                content,
                "            <div class=\"checkbox-flex-container\">{}<label for=\"course_show_announcements_on_home_page\">Show recent announcements on Course home page</label><br/></div>\n            <select{} style=\"width: 75px\" name=\"course[home_page_announcement_limit]\" id=\"course_home_page_announcement_limit\">",
                render_checkbox("course_show_announcements_on_home_page", "course[show_announcements_on_home_page]", show_ann, !can_manage, None),
                if !can_manage || !show_ann { " disabled=\"disabled\"" } else { "" },
            );
            for n in 1..=15 {
                let sel = if n == ann_limit { " selected=\"selected\"" } else { "" };
                let _ = write!(content, "<option{sel} value=\"{n}\">{n}</option>");
            }
            content.push_str("</select><label for=\"course_home_page_announcement_limit\">Number of announcements shown on the homepage</label><br/>\n");
        }

        let forum_att = !course_settings.get("allow_student_forum_attachments").is_some_and(|v| !matches!(v, yaml_rust2::Yaml::Boolean(true)));
        let disc_topics = !course_settings.get("allow_student_discussion_topics").is_some_and(|v| matches!(v, yaml_rust2::Yaml::Boolean(false)));
        let disc_edit = !course_settings.get("allow_student_discussion_editing").is_some_and(|v| matches!(v, yaml_rust2::Yaml::Boolean(false)));
        let org_groups = !course_settings.get("allow_student_organized_groups").is_some_and(|v| matches!(v, yaml_rust2::Yaml::Boolean(false)));
        let hide_final = course_settings.truthy("hide_final_grades");
        let hide_dist = course_settings.truthy("hide_distribution_graphs");
        let hide_sec = course_settings.truthy("hide_sections_on_course_users_page");
        let lock_ann = course_inherited_bool(course.settings.as_deref(), &account_chain, "lock_all_announcements", false);

        let _ = write!(
            content,
            "            <div class=\"checkbox-flex-container\">{}<label for=\"course_allow_student_forum_attachments\">Let students attach files to discussions</label><br/></div>\n",
            render_checkbox("course_allow_student_forum_attachments", "course[allow_student_forum_attachments]", forum_att, !can_manage, None),
        );
        if !elementary_subject {
            let _ = write!(
                content,
                "            <div class=\"checkbox-flex-container\">{}<label for=\"course_allow_student_discussion_topics\">Let students create discussion topics</label><br/></div>\n",
                render_checkbox("course_allow_student_discussion_topics", "course[allow_student_discussion_topics]", disc_topics, !can_manage, None),
            );
        }
        let _ = write!(
            content,
            concat!(
                "            <div class=\"checkbox-flex-container\">{}<label for=\"course_allow_student_discussion_editing\">Let students edit or delete their own discussion replies</label><br/></div>\n",
                "            <div class=\"checkbox-flex-container\">{}<label for=\"course_allow_student_organized_groups\">Let students organize their own groups</label><br/></div>\n",
                "            <div class=\"checkbox-flex-container\">{}<label for=\"course_hide_final_grades\">Hide totals in student grades summary</label><br/></div>\n",
            ),
            render_checkbox("course_allow_student_discussion_editing", "course[allow_student_discussion_editing]", disc_edit, !can_manage, None),
            render_checkbox("course_allow_student_organized_groups", "course[allow_student_organized_groups]", org_groups, !can_manage, None),
            render_checkbox("course_hide_final_grades", "course[hide_final_grades]", hide_final, !can_manage, None),
        );
        if outcome_gb_flag && student_outcome_gb_flag && default_lmgb_flag {
            let def_lmgb = course_settings.truthy("default_student_gradebook_view");
            let _ = write!(
                content,
                "            <div class=\"checkbox-flex-container\">{}<label for=\"course_default_student_gradebook_view\">Default students to Learning Mastery tab</label><br/></div>\n",
                render_checkbox("course_default_student_gradebook_view", "course[default_student_gradebook_view]", def_lmgb, !can_manage, None),
            );
        }
        if !elementary_subject && !(course_rqd && rqd_flag) {
            let _ = write!(
                content,
                "            <div class=\"checkbox-flex-container\">{}<label for=\"course_hide_distribution_graphs\">Hide grade distribution graphs from students</label><br/></div>\n",
                render_checkbox("course_hide_distribution_graphs", "course[hide_distribution_graphs]", hide_dist, !can_manage, None),
            );
        }
        if has_multiple_sections {
            let _ = write!(
                content,
                "            <div class=\"checkbox-flex-container\">{}<label for=\"course_hide_sections_on_course_users_page\">Hide sections on the People page from students</label><br/></div>\n",
                render_checkbox("course_hide_sections_on_course_users_page", "course[hide_sections_on_course_users_page]", hide_sec, !can_manage, None),
            );
        }
        if !elementary_subject {
            if !can_manage || lock_ann_locked {
                let _ = write!(
                    content,
                    "            <div class=\"checkbox-flex-container\"><span data-tooltip title=\"This setting is locked on account level\" class='checkbox-flex-container' style=\"color: #767676;\">{}<label for=\"course_lock_all_announcements\">Disable comments on announcements</label><br /></span></div>\n",
                    render_checkbox("course_lock_all_announcements", "course[lock_all_announcements]", lock_ann, true, None),
                );
            } else {
                let _ = write!(
                    content,
                    "            <div class=\"checkbox-flex-container\">{}<label for=\"course_lock_all_announcements\">Disable comments on announcements</label><br /></div>\n",
                    render_checkbox("course_lock_all_announcements", "course[lock_all_announcements]", lock_ann, false, None),
                );
            }
        }

        let wiki_roles = course.default_wiki_editing_roles.as_deref().unwrap_or("teachers");
        let readable_wiki = match wiki_roles {
            "teachers,students" => "Teacher and Students",
            "teachers,students,public" => "Anyone",
            _ => "Only Teachers",
        };
        let _ = write!(
            content,
            "            <select{} name=\"course[default_wiki_editing_roles]\" id=\"course_default_wiki_editing_roles\">",
            if can_manage { "" } else { " disabled=\"disabled\"" }
        );
        for &(lbl, val) in &[
            ("Only Teachers", "teachers"),
            ("Teacher and Students", "teachers,students"),
            ("Anyone", "teachers,students,public"),
        ] {
            let sel = if course.default_wiki_editing_roles.as_deref() == Some(val) { " selected=\"selected\"" } else { "" };
            let _ = write!(content, "<option{sel} value=\"{val}\">{lbl}</option>");
        }
        let _ = write!(
            content,
            "</select><label for=\"course_default_wiki_editing_roles\">can create, rename, and edit course pages by default</label><br/>\n            <div class=\"changed_default_wiki_editing_roles\" style=\"display: none; padding-left: 20px; font-size: 0.8em;\"><input type=\"checkbox\" name=\"update_default_pages\" id=\"update_default_pages\"/><label for=\"update_default_pages\">Change pages currently editable by &quot;<span>{readable_wiki}</span>&quot; to &quot;<span class=\"default_wiki_editing_roles_change\">&nbsp;</span>&quot;.</label></div>\n"
        );

        // CSP setting if `javascript_csp` feature flag is enabled on account
        if can_view_csp {
            let csp_disabled = course_settings.truthy("csp_disabled");
            let can_update_csp = can_manage_account_settings;
            let _ = write!(
                content,
                "            <div class=\"checkbox-flex-container\">{}<label for=\"course_disable_csp\">Disable Content Security Policy</label></div>\n",
                render_checkbox("course_disable_csp", "course[disable_csp]", csp_disabled, !can_update_csp, None)
            );
        }

        content.push_str("          </div>\n");
    }
    content.push_str("        </div>\n      </div>\n");
    if can_manage {
        content.push_str(
            "      <footer class=\"sticky-footer\">\n        <div>\n          <span class=\"course_form\"><div class=\"form-actions-sticky-footer\"><button type=\"submit\" class=\"btn btn-primary\">Update Course Details</button></div></span>\n        </div>\n      </footer>\n",
        );
    }
    content.push_str("    </div>\n    </form>\n  </div>\n");

    // `#tab-sections-mount`
    let c_start_str = course.start_at.map(|t| format_date_long(zone.utc_to_local(t))).unwrap_or_else(|| "(no date)".into());
    let c_end_str = course.conclude_at.map(|t| format_date_long(zone.utc_to_local(t))).unwrap_or_else(|| "(no date)".into());
    let t_start_str = term_info.as_ref().and_then(|t| t.start_at).map(|t| format_date_long(zone.utc_to_local(t))).unwrap_or_else(|| "(no date)".into());
    let t_end_str = term_info.as_ref().and_then(|t| t.end_at).map(|t| format_date_long(zone.utc_to_local(t))).unwrap_or_else(|| "(no date)".into());
    let _ = write!(
        content,
        "  <div id=\"tab-sections-mount\">\n    <h2 style=\"margin-top: 10px;\">Course Sections</h2>\n    <div class=\"course_section_dates\">Course Start Date: {c_start_str} | Course End Date: {c_end_str}</div>\n    <div class=\"course_section_dates\">Term Start Date: {t_start_str} | Term End Date: {t_end_str}</div>\n    <ul id=\"sections\">\n"
    );
    if ctx.can("manage_sections_add") {
        let _ = write!(
            content,
            "      <li><form id=\"add_section_form\" class=\"form-inline\" style=\"margin-top: 20px;\" action=\"/courses/{cid}/sections\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf}<h3><label for=\"course_section_name\">Add a New Section:</label></h3><input type=\"text\" name=\"course_section[name]\" id=\"course_section_name\" /><button class=\"btn btn-primary\" type=\"submit\" title=\"Add Section\" aria-label=\"Add Section\"><i class=\"icon-plus\" role=\"presentation\"></i> Section</button></form></li>\n"
        );
    }
    let _ = write!(
        content,
        "      <li class=\"section_blank\" style=\"display: none;\"><a href=\"/courses/{cid}/sections/%7B%7B%20id%20%7D%7D\" class=\"name\"></a><span class=\"section_links\"><a class=\"Button Button--icon-action no-hover edit_section_link\" role=\"button\" href=\"/courses/{cid}/sections/%7B%7B%20id%20%7D%7D\" title=\"Edit Section\"><i class=\"icon-edit\" aria-hidden=\"true\"></i><span class=\"screenreader-only\">Edit Section &quot;%%name%%&quot;</span></a><a class=\"Button Button--icon-action delete_section_link\" role=\"button\" href=\"/courses/{cid}/sections/%7B%7B%20id%20%7D%7D\" title=\"Delete Section\" class=\"no-hover\"><i class=\"icon-end\" aria-hidden=\"true\"></i><span class=\"screenreader-only\">Delete Section &quot;%%name%%&quot;</span></a></span><div class=\"course_section_dates\">Start Date: (no date) | End Date: (no date)</div><div class=\"clear\"></div></li>\n"
    );
    let can_edit_sec = ctx.can("manage_sections_edit");
    let can_del_sec = ctx.can("manage_sections_delete");
    let can_read_sec = ctx.can("read_roster");
    for s in &sections {
        let sname = html_escape(&s.name);
        let u_lbl = if s.enrollment_count == 1 {
            "1 User".to_string()
        } else {
            format!("{} Users", s.enrollment_count)
        };
        let sis_part = s
            .sis_source_id
            .as_deref()
            .filter(|x| !x.is_empty())
            .map(|x| format!(",\n                SIS ID: {}\n              ", html_escape(x)))
            .unwrap_or_default();
        let s_start = s.start_at.map(|t| format_date_long(zone.utc_to_local(t))).unwrap_or_else(|| "(no date)".into());
        let s_end = s.end_at.map(|t| format_date_long(zone.utc_to_local(t))).unwrap_or_else(|| "(no date)".into());
        content.push_str("      <li class=\"section\">");
        if can_read_sec && s.course_id == cid {
            let _ = write!(content, "<a href=\"/courses/{cid}/sections/{}\" class=\"name\">{sname}</a>", s.id);
        } else {
            let _ = write!(content, "<span class=\"name\">{sname}</span>");
        }
        let _ = write!(content, "<span class=\"users_count\">(\n              {u_lbl}{sis_part}\n            )</span>");
        if s.course_id == cid {
            content.push_str("<span class=\"section_links\">");
            if can_edit_sec && s.sis_source_id.as_deref().unwrap_or("").is_empty() {
                let _ = write!(
                    content,
                    "<a class=\"Button Button--icon-action edit_section_link\" role=\"button\" title=\"Edit Section\" href=\"/courses/{cid}/sections/{}\"><i class=\"icon-edit\" aria-hidden=\"true\"></i><span class=\"screenreader-only\">Edit Section &quot;{sname}&quot;</span></a>",
                    s.id
                );
            }
            if can_del_sec {
                if s.enrollment_count == 0 {
                    let _ = write!(
                        content,
                        "<a class=\"Button Button--icon-action delete_section_link\" role=\"button\" title=\"Delete Section\" href=\"/courses/{cid}/sections/{}\"><i class=\"icon-end\" aria-hidden=\"true\"></i><span class=\"screenreader-only\">Delete Section &quot;{sname}&quot;</span></a>",
                        s.id
                    );
                } else {
                    let _ = write!(
                        content,
                        "<a class=\"Button Button--icon-action cant_delete_section_link\" role=\"button\" href=\"#\" title=\"You can&#39;t delete sections that have users enrolled\"><i class=\"icon-end\" aria-hidden=\"true\"></i><span class=\"screenreader-only\">Delete Section &quot;{sname}&quot;</span></a>"
                    );
                }
            }
            content.push_str("</span>");
        }
        let _ = write!(content, "<div class=\"course_section_dates\">Start Date: {s_start} | End Date: {s_end}</div>");
        if let Some(other) = s.crosslist_id {
            let direction = if s.course_id == cid { "From" } else { "To" };
            let name = html_escape(s.crosslist_name.as_deref().unwrap_or_default());
            let _ = write!(
                content,
                "<div class=\"course_section_crosslist\"><span>Section Crosslisted {direction}:  <a href=\"{base_url}/courses/{other}\"> {name} </a></span></div>",
            );
        }
        content.push_str("<div class=\"clear\"></div></li>\n");
    }
    let _ = write!(
        content,
        "    </ul>\n    <form id=\"edit_section_form\" style=\"display: none;\" action=\"\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" />{csrf}<input id=\"course_section_name_edit\" aria-label=\"Edit section name\" type=\"text\" name=\"course_section[name]\" /></form>\n  </div>\n"
    );

    if insights {
        content.push_str("  <div id=\"tab-criteria-mount\"></div>\n");
    }

    // `#tab-navigation-mount`
    if can_update && !elementary_homeroom {
        content.push_str("  <div id=\"tab-navigation-mount\">\n    <h2 class=\"screenreader-only\">Course Navigation</h2>\n    <div class=\"screenreader-only drag_and_drop_warning\" tabindex=\"0\">Warning: For improved accessibility in reordering Course Navigation elements, please use the Move To Dialog option found in the menu.</div>\n");
        if course_settings_nav_react {
            let _ = write!(
                content,
                "    <form id=\"course_navigation_settings_form\" title=\"Edit Course Navigation\" action=\"/courses/{cid}/update_nav\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf}<input type=\"hidden\" name=\"tabs_json\" id=\"tabs_json\" value=\"[]\" /></form>\n    <div id=\"course_navigation_settings_container\"></div>\n"
            );
        } else {
            let nav_help = if elementary_subject {
                "Drag and drop items to reorder them in the subject navigation."
            } else {
                "Drag and drop items to reorder them in the course navigation."
            };
            let nav_help_k5 = if elementary_subject {
                "<p style=\"font-size: 0.8em; margin: 6px 0 0\">If enabled, LTI tools will always appear last under the Resources tab in the order you choose.</p>"
            } else {
                ""
            };
            let _ = write!(
                content,
                "    <form id=\"nav_form\" title=\"Edit Course Navigation\" action=\"/courses/{cid}/update_nav\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{csrf}<input type=\"hidden\" name=\"tabs_json\" id=\"tabs_json\" value=\"[]\" />\n      <div style=\"width: 400px; padding-top: 10px\"><p style=\"margin: 0\">{nav_help}</p>{nav_help_k5}</div>\n      <h3 class=\"screenreader-only\">Enabled Links</h3>\n      <ul id=\"nav_enabled_list\" class=\"nav_list connectedSortable\"><li class=\"disabled\" aria-hidden=\"true\" style=\"height: 1px\"></li>\n"
            );
            for t in &sortable_tabs_json {
                if t.get("hidden").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                let tid = match t.get("id") {
                    Some(Value::Number(n)) => n.to_string(),
                    Some(Value::String(s)) => s.clone(),
                    _ => String::new(),
                };
                let lbl = html_escape(t.get("label").and_then(Value::as_str).unwrap_or(""));
                let dmsg = html_escape(t.get("disabled_message").and_then(Value::as_str).unwrap_or(""));
                let immovable = t.get("immovable").and_then(Value::as_bool) == Some(true);
                let en_cls = if immovable { "" } else { " enabled" };
                let handle = if immovable { "&nbsp;" } else { "<i class=\"icon-drag-handle\"></i>" };
                let _ = write!(
                    content,
                    "        <li aria-label=\"{lbl}\" class=\"navitem{en_cls}\" id=\"nav_edit_tab_id_{tid}\"><div class=\"draggable_handle\">{handle}</div><div class=\"navitem_content\">{lbl} <span class=\"disabled_message\">{dmsg}</span></div>"
                );
                if !immovable {
                    let _ = write!(
                        content,
                        "<div class=\"admin-links\"><a class=\"al-trigger al-trigger-gray\" role=\"button\" href=\"#\"><i class=\"icon-more\" aria-hidden=\"true\"></i><span class=\"screenreader-only\">Settings for {lbl}</span></a><ul class=\"al-options\" role=\"menu\" tabindex=\"0\" aria-hidden=\"true\" aria-expanded=\"false\" aria-activedescendant=\"content-2\"><li role=\"presentation\"><a href=\"#\" class=\"icon-x disable_nav_item_link\" id=\"disable_nav_item_link_{tid}\" role=\"menuitem\" title=\"Disable this item\">Disable</a></li><li role=\"presentation\"><a href=\"#\" class=\"icon-updown move_nav_item_link\" id=\"move_nav_item_link_{tid}\" role=\"menuitem\" title=\"Move this item\">Move</a></li></ul></div>"
                    );
                }
                content.push_str("</li>\n");
            }
            let drag_details = if elementary_subject {
                ""
            } else {
                "Disabling most pages will cause students who visit those pages to be redirected to the course home page."
            };
            let _ = write!(
                content,
                "      </ul>\n      <h3 class=\"screenreader-only\">Disabled Links</h3>\n      <ul id=\"nav_disabled_list\" class=\"nav_list connectedSortable\"><li class=\"disabled\">Drag items here to hide them from students.<div style=\"font-size: 0.8em;\">{drag_details}</div></li>\n"
            );
            for t in &sortable_tabs_json {
                if t.get("hidden").and_then(Value::as_bool) != Some(true) {
                    continue;
                }
                let tid = match t.get("id") {
                    Some(Value::Number(n)) => n.to_string(),
                    Some(Value::String(s)) => s.clone(),
                    _ => String::new(),
                };
                let lbl = html_escape(t.get("label").and_then(Value::as_str).unwrap_or(""));
                let dmsg = html_escape(t.get("disabled_message").and_then(Value::as_str).unwrap_or(""));
                let _ = write!(
                    content,
                    "        <li aria-label=\"{lbl}\" class=\"navitem enabled\" id=\"nav_edit_tab_id_{tid}\"><div class=\"draggable_handle\"><i class=\"icon-drag-handle\"></i></div><div class=\"navitem_content\">{lbl} <span class=\"disabled_message\">{dmsg}</span></div><div class=\"admin-links\"><a class=\"al-trigger al-trigger-gray\" role=\"button\" href=\"#\"><i class=\"icon-more\" aria-hidden=\"true\"></i><span class=\"screenreader-only\">Settings for {lbl}</span></a><ul id=\"content-2\" class=\"al-options\" role=\"menu\" tabindex=\"0\" aria-hidden=\"true\" aria-expanded=\"false\" aria-activedescendant=\"content-3\"><li role=\"presentation\"><a href=\"#\" class=\"icon-plus enable_nav_item_link\" id=\"enable_nav_item_link_{tid}\" role=\"menuitem\" title=\"Enable this item\">Enable</a></li><li role=\"presentation\"><a href=\"#\" class=\"icon-updown move_nav_item_link\" id=\"move_nav_item_link_{tid}\" role=\"menuitem\" title=\"Move this item\">Move</a></li></ul></div></li>\n"
                );
            }
            content.push_str("      </ul>\n      <p><button type=\"submit\" class=\"btn btn-primary\">Save</button></p>\n    </form>\n");
        }
        content.push_str("  </div>\n");
    }

    // `#tab-tools-mount`, `#tab-features-mount`, `#tab-integrations-mount`
    if !elementary_homeroom {
        content.push_str("  <div id=\"tab-tools-mount\">\n    <div id=\"external_tools\"></div>\n  </div>\n");
    }
    if apps_tab {
        content.push_str("  <div id=\"tab-apps-mount\"></div>\n");
    }
    if publishing_enabled && !elementary_homeroom {
        let _ = write!(content, r##"<div id="tab-grade-publishing-mount">
          <h2>Grade Syncing</h2>
          <form id="publish_to_sis_form" style="display: none;" action="/courses/{cid}/details/sis_publish" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{csrf}</form>
          <a href="#" id="publish_grades_link" class="btn disabled">...</a>
          <ul id="publish_grades_messages"></ul>
        </div>
"##);
    }
    if show_alerts_tab {
        content.push_str("  <div id=\"tab-alerts-mount\">\n    <div id=\"alerts_mount_point\"></div>\n  </div>\n");
    }
    if ctx.can("view_feature_flags") && !elementary_homeroom {
        content.push_str("  <div id=\"tab-features-mount\"></div>\n");
    }
    if can_update && msft_sync_flag && !elementary_homeroom {
        content.push_str("  <div id=\"tab-integrations-mount\"></div>\n");
    }
    if quiz_settings {
        content.push_str("  <div id=\"tab-quiz-settings-mount\"></div>\n");
    }
    content.push_str("</div>\n");

    // `#move_course_dialog` (site admin)
    if site_admin_can_manage_courses {
        let _ = write!(
            content,
            "<div id=\"move_course_dialog\" style=\"display: none;\"><h2>Move the course to another root account</h2>Select a new root account for this course.  After you move the course you&#39;ll want to specify a new department for the course as well.<form action=\"{base_url}/courses/{cid}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" /><input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" />{csrf}<div class=\"button-container\"><button type=\"button\" class=\"btn cancel_button\">Cancel</button><button type=\"submit\" class=\"btn btn-primary\">Move Course</button></div></form></div>\n"
        );
    }

    // `#edit_letter_grades_form` (`shared/_grading_standard`)
    let gs_id_attr = course_gs
        .as_ref()
        .map(|g| g.id.to_string())
        .unwrap_or_else(|| "blank".into());
    let gs_title = course_gs
        .as_ref()
        .and_then(|g| g.title.as_deref())
        .unwrap_or("Default Grading Scheme");
    let gs_rows: Vec<(String, f64)> = course_gs
        .as_ref()
        .and_then(|g| parse_grading_standard_data(g.data.as_deref()))
        .unwrap_or_else(|| {
            DEFAULT_GRADING_SCHEME
                .iter()
                .map(|(k, v)| ((*k).to_string(), *v))
                .collect()
        });
    let default_gs_json = serde_json::to_string(
        &DEFAULT_GRADING_SCHEME
            .iter()
            .map(|(k, v)| json!([k, v]))
            .collect::<Vec<_>>(),
    )
    .unwrap_or_default();
    let esc_gs_title = html_escape(gs_title);
    let _ = write!(
        content,
        "<div id=\"edit_letter_grades_form\" style=\"display: none;\" data-context_code=\"course_{cid}\">\n  <div class=\"grading_standard\" id=\"grading_standard_{gs_id_attr}\">\n    <div class=\"display_grading_standard\">\n      <div class=\"standard_title text-center\">\n"
    );
    if can_manage {
        let find_img = page::assets::get()
            .ok()
            .and_then(|a| a.url_for("images/find.png"))
            .unwrap_or_else(|| "/images/find.png".into());
        let _ = write!(
            content,
            "        <div style=\"float: right;\" class=\"displaying links\"><a href=\"#\" class=\"find_grading_standard_link no-hover\" aria-label=\"Find an Existing Grading Scheme\" title=\"Find an Existing Grading Scheme\"><img alt=\"Find\" src=\"{find_img}\" /> Select Another Scheme</a><a aria-label=\"Edit Grading Scheme {esc_gs_title}\" class=\"edit_grading_standard_link no-hover\" href=\"#\" title=\"Edit Grading Scheme {esc_gs_title}\"><i class=\"icon-edit standalone-icon\"></i></a><a aria-label=\"Remove Grading Scheme {esc_gs_title}\" class=\"remove_grading_standard_link no-hover\" href=\"#\" title=\"Remove Grading Scheme {esc_gs_title}\"><i class=\"icon-end standalone-icon\"></i></a></div>\n"
        );
    }
    let _ = write!(
        content,
        "        <strong class=\"displaying title\">{esc_gs_title}</strong>\n        <div class=\"editing_box\"><label for=\"grading_standard_title\">Scheme Name:</label><input type=\"text\" id=\"grading_standard_title\" name=\"grading_standard[title]\" class=\"scheme_name\" value=\"{esc_gs_title}\" style=\"width: 200px;\"/></div>\n      </div>\n      <table style=\"width: 100%; margin-bottom: 20px;\" class=\"grading_standard_data\">\n        <caption class=\"screenreader-only\">Current grading scheme for this assignment</caption>\n        <thead><tr><th id=\"name_header\" style=\"text-align: left; padding-right: 10px; width: 25%;\">Name:</th><th colspan=\"3\" style=\"width: 75%;\"><div style=\"float: left; margin-left: 10px;\">Range:</div><div class=\"clear\"></div></th></tr></thead>\n"
    );
    if let Some((first, _)) = gs_rows.first() {
        let _ = write!(
            content,
            "        <tr class=\"insert_grading_standard\" style=\"display: none; font-size: 0.7em; line-height: 0.6em;\"><td colspan=\"4\"><a aria-label=\"insert above {}\" class=\"insert_grading_standard_link\" href=\"#\">insert here</a></td></tr>\n",
            html_escape(first)
        );
    }
    for (idx, (lbl, bound)) in gs_rows.iter().enumerate() {
        let esc_lbl = html_escape(lbl);
        let max_str = if idx == 0 {
            "100".to_string()
        } else {
            pct_round2(gs_rows[idx - 1].1)
        };
        let min_str = pct_round2(*bound);
        let value_str = ruby_float(*bound * 100.0);
        let lt_prefix = if idx == 0 { "" } else { "&lt; " };
        let _ = write!(
            content,
            "        <tr class=\"grading_standard_row\"><td style=\"width: 25%;\"><div class=\"editing_box\"><input type=\"text\" class=\"standard_name\" name=\"grading_standard[standard_data][scheme_{idx}][name]\" value=\"{esc_lbl}\" style=\"width: 100px;\" aria-labelledby=\"name_header\"/></div><div class=\"displaying name\">{esc_lbl}</div></td><td style=\"padding: 2px 5px; width: 25%;\" class=\"max_score_cell\" aria-label=\"Upper limit of range\"><div class=\"editing_box\" aria-hidden=\"true\"><span class=\"edit_max_score\">{max_str}</span>%</div><div class=\"displaying\"><span class=\"max_score\">{lt_prefix}{max_str}</span>%</div></td><td style=\"padding: 2px 5px; width: 25%;\"><div class=\"editing_box\"><span style=\"padding-right: 5px;\" aria-hidden=\"true\"> to </span><input type=\"text\" class=\"standard_value\" title=\"Lower limit of range\" aria-label=\"Lower limit of range\" name=\"grading_standard[standard_data][scheme_{idx}][value]\" value=\"{value_str}\" style=\"width: 37px;\"/>%</div><div class=\"displaying\"><span style=\"padding-right: 5px;\"> to </span><span class=\"min_score\">{min_str}</span>%</div></td><td class=\"editing_box\" style=\"padding: 2px 5px 2px 15px; width: 25%;\"><a aria-label=\"Remove row {esc_lbl}\" class=\"delete_row_link no-hover\" href=\"#\" tabindex=\"0\" title=\"Remove row\"><i class=\"icon-end standalone-icon\"></i></a></td></tr>\n        <tr class=\"insert_grading_standard\" style=\"display: none; font-size: 0.7em; line-height: 0.6em;\"><td colspan=\"4\"><a aria-label=\"insert below {esc_lbl}\" class=\"insert_grading_standard_link\" href=\"#\">insert here</a></td></tr>\n"
        );
    }
    let _ = write!(
        content,
        concat!(
            "        <tr class=\"grading_standard_row blank\" style=\"display: none;\"><td><div class=\"editing_box\"><input type=\"text\" class=\"standard_name\" name=\"grading_standard[standard_data][scheme_blank][name]\" value=\"\" style=\"width: 100px;\"/></div><div class=\"displaying\">&nbsp;</div></td><td style=\"padding: 2px 5px;\"><div class=\"editing_box\"><span style=\"padding-right: 5px;\"> to </span><span class=\"edit_max_score\">&nbsp;</span>%</div><div class=\"displaying\"><span style=\"padding-right: 5px;\"> to </span><span class=\"max_score\">&nbsp;</span>%</div></td><td style=\"padding: 2px 5px;\"><div class=\"editing_box\"><input type=\"text\" class=\"standard_value\" name=\"grading_standard[standard_data][scheme_blank][value]\" value=\"\" style=\"width: 30px;\"/>%</div><div class=\"displaying\"><span class=\"min_score\">&nbsp;</span>%</div></td><td class=\"editing_box\" style=\"padding: 2px 5px 2px 15px;\"><a href=\"#\" class=\"delete_row_link no-hover\"><i class=\"icon-end standalone-icon\"></i></a></td></tr>\n",
            "      </table>\n",
            "      <div class=\"displaying\" style=\"text-align: right;\">{manage_gs_link}<button type=\"button\" class=\"done_button btn\">Done</button></div>\n",
            "      <div class=\"editing_box form-actions\"><button type=\"button\" class=\"btn cancel_button\">Cancel</button><button type=\"button\" class=\"btn btn-primary save_button\">Save</button></div>\n",
            "    </div>\n",
            "    <div style=\"display: none;\" class=\"find_grading_standard\"><a href=\"/courses/{cid}/grading_standards\" rel=\"nofollow\" class=\"grading_standards_url\" style=\"display: none;\">&nbsp;</a><div class=\"loading_message\" style=\"margin: 10px; text-align: center;\">Loading Grading Schemes...</div><table class=\"side_tabs_table grading_standards_holder\" style=\"display: none;\"><tr><td class=\"left\"><ul class=\"grading_standards_select unstyled_list side_tabs\"><li class=\"grading_standard_select blank\" style=\"display: none;\"><a href=\"#\"><span class=\"title\">Some standard</span><span class=\"id\" style=\"display: none;\">&nbsp;</span></a><div class=\"display_name\" style=\"font-size: 0.8em;\">Full name, smaller text</div></li></ul></td><td class=\"right\"><div class=\"side_tabs_content grading_standards\"><div style=\"margin-bottom: 10px; display: none;\" class=\"grading_standard_brief blank\"><span class=\"id\" style=\"display: none;\">&nbsp;</span><div><div class=\"pull-left\"><a href=\"#\" class=\"select_grading_standard_link\"><b class=\"title\">&nbsp;</b></a><span class=\"user_name\" style=\"padding-left: 10px; font-size: 0.8em; color: #888;\">&nbsp;</span></div><div class=\"clear\"></div></div><div class=\"clear\"></div><div style=\"margin-left: 30px;\" class=\"details\"><table style=\"font-size: 0.8em;\"><tr class=\"details_row blank\" style=\"display: none;\"><td class=\"name\" style=\"padding-right: 20px;\">&nbsp;</td><td style=\"padding: 2px 5px;\"><span class=\"value\">&nbsp;</span>%</td><td style=\"padding: 2px 5px;\"> to </td><td style=\"padding: 2px 5px;\"><span class=\"next_value\">&nbsp;</span>%</td></tr></table></div><button type=\"button\" class=\"btn select_grading_standard_link\">Use This Grading Scheme</button></div></div></td></tr></table><div style=\"margin-top: 5px; text-align: right\"><a href=\"#\" class=\"cancel_find_grading_standard_link\">Cancel</a></div></div>\n",
            "    <a href=\"{gs_update_href}\" style=\"display: none;\" class=\"update_grading_standard_url\">&nbsp;</a>\n",
            "    <textarea id=\"default_grading_standard_data\" style=\"display: none;\">{default_gs_json}</textarea>\n",
            "  </div>\n",
            "  <a href=\"/courses/{cid}/grading_standards\" style=\"display: none;\" class=\"create_grading_standard_url\">&nbsp;</a>\n",
            "  <a href=\"/courses/{cid}/grading_standards/%7B%7B%20id%20%7D%7D\" style=\"display: none;\" id=\"update_grading_standard_url\">&nbsp;</a>\n",
            "  <a href=\"/courses/{cid}\" style=\"display: none;\" id=\"update_course_url\">&nbsp;</a>\n",
            "</div>\n",
        ),
        manage_gs_link = if can_manage {
            format!("<a href=\"/courses/{cid}/grading_standards\">manage grading schemes</a>")
        } else {
            String::new()
        },
        cid = cid,
        default_gs_json = html_escape(&default_gs_json),
        gs_update_href = course_gs
            .as_ref()
            .map(|g| match (g.context_type.as_deref(), g.context_id) {
                (Some("Account"), Some(id)) => format!("/accounts/{id}/grading_standards/{}", g.id),
                (Some("Course"), Some(id)) => format!("/courses/{id}/grading_standards/{}", g.id),
                _ => format!("/courses/{cid}/grading_standards/{}", g.id),
            })
            .unwrap_or_else(|| "#".into()),
    );

    let mut css_bundles = vec!["course_settings", "settings_sidebar"];
    if can_manage {
        css_bundles.push("locale");
    }
    css_bundles.push("side_tabs_table");

    let mut js_bundles = vec!["course_settings", "settings_sidebar"];
    if can_manage {
        js_bundles.push("locale");
    }
    if !elementary_homeroom {
        js_bundles.push("external_apps");
    }
    // the settings view's own check; this action already requires `read_as_admin`
    if flag_on(&req, &shell, ContextRef::Account(course.account_id), "horizon_course_setting").await? {
        js_bundles.push("horizon_toggle");
    }

    let page = ctx.page_k5_mode(
        &shell,
        Page {
            title: Some(format!("Course Details: {course_name}")),
            js_bundles,
            css_bundles,
            env,
            remotes: Some(Value::Object(remotes)),
            crumbs: vec![Crumb::link("Settings", format!("/courses/{cid}/details"))],
            active_tab: Some("settings".into()),
            context_in_env: true,
            content,
            right_side: Some(right),
            raw_env_keys: vec!["ALERTS"],
            csp: csp_policy,
            ..Page::default()
        },
    );
    page::render(&req, &shell, page).await
}

fn parse_grading_standard_data(raw: Option<&str>) -> Option<Vec<(String, f64)>> {
    let s = raw?;
    let val = yaml::decode(s).ok()?;
    let YamlVal::Array(items) = val else {
        return None;
    };
    let mut out = Vec::new();
    for item in items {
        if let YamlVal::Array(pair) = item {
            if pair.len() >= 2 {
                let name = match &pair[0] {
                    YamlVal::Str(s) => s.clone(),
                    _ => continue,
                };
                let score = match &pair[1] {
                    YamlVal::Float(f) => *f,
                    YamlVal::Int(i) => *i as f64,
                    YamlVal::Str(s) => s.parse().unwrap_or(0.0),
                    _ => continue,
                };
                out.push((name, score));
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// `Lti::ExternalToolTab#tabs`' hash for a tool, as `tabs_available` returns it
/// for reordering, plus the settings page's `disabled_message`.
fn tool_tab_json(t: &crate::page::Tab, course_id: i64, disabled_msg: &str) -> Value {
    if let TabId::MessageHandler(mh) = t.id {
        // `Lti::MessageHandler.lti_apps_tabs`
        return json!({
            "id": format!("lti/message_handler_{mh}"),
            "label": t.label,
            "css_class": format!("lti/message_handler_{mh}"),
            "href": "course_basic_lti_launch_request_path",
            "visibility": null,
            "external": true,
            "hidden": t.hidden,
            "args": { "message_handler_id": mh.to_string(), "resource_link_fragment": "nav", "course_id": course_id.to_string() },
            "disabled_message": disabled_msg,
        });
    }
    let TabId::Tool(tool_id) = t.id else { unreachable!("tool tab") };
    let mut args = vec![json!(course_id), json!(tool_id)];
    let mut obj = Map::new();
    obj.insert("id".into(), json!(format!("context_external_tool_{tool_id}")));
    obj.insert("label".into(), json!(t.label));
    obj.insert("css_class".into(), json!(format!("context_external_tool_{tool_id}")));
    obj.insert("visibility".into(), t.visibility.as_ref().map_or(Value::Null, |v| json!(v)));
    obj.insert("href".into(), json!("course_external_tool_path"));
    obj.insert("external".into(), json!(true));
    obj.insert("hidden".into(), json!(t.hidden));
    if t.target.as_deref() == Some("_blank") {
        args.push(json!({"display": "borderless"}));
        obj.insert("args".into(), Value::Array(args));
        obj.insert("target".into(), json!("_blank"));
    } else {
        obj.insert("args".into(), Value::Array(args));
    }
    obj.insert("disabled_message".into(), json!(disabled_msg));
    Value::Object(obj)
}

/// `tabs_available` on a tab saved in `tab_configuration` (Home is
/// re-added from the defaults): the saved hash keeps its own keys, gets the
/// tab's label, href, css_class, args, visibility, external and icon (nil
/// when absent), then target and link_context_type when set, then the keys
/// added after (`hidden_unused`, `immovable`, `disabled_message`).
fn merge_saved_entry(items: &[YamlVal], tab: &Map<String, Value>) -> Result<Option<Map<String, Value>>, Fallback> {
    let Some(id) = tab.get("id").and_then(Value::as_str).filter(|id| *id != "0") else { return Ok(None) };
    for item in items {
        let Value::Object(mut saved) = crate::api::raised::yaml_json(item)? else { continue };
        let saved_id = match saved.get("id") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => continue,
        };
        if saved_id != id {
            continue;
        }
        saved.insert("id".into(), json!(id));
        for key in ["label", "href", "css_class", "args", "visibility", "external", "icon"] {
            saved.insert(key.into(), tab.get(key).cloned().unwrap_or(Value::Null));
        }
        for key in ["target", "link_context_type"] {
            if let Some(v) = tab.get(key).filter(|v| !v.is_null() && **v != Value::Bool(false)) {
                saved.insert(key.into(), v.clone());
            }
        }
        for key in ["hidden_unused", "immovable", "disabled_message"] {
            if let Some(v) = tab.get(key) {
                saved.insert(key.into(), v.clone());
            }
        }
        return Ok(Some(saved));
    }
    Ok(None)
}
