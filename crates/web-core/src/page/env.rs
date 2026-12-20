//! The base `ENV` (`ApplicationController#js_env`'s defaults), in Rails' key
//! order, for a request whose `js_env` is first built with no `@context`.

use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256, Sha512};

use super::assets::Assets;
use super::shell::{BRAND_ACCOUNT_FEATURES, Owner, ROOT_ACCOUNT_FEATURES, SITE_ADMIN_FEATURES, Shell};

/// `Lti::Launch::FRAME_ALLOWANCES`.
const FRAME_ALLOWANCES: &[&str] = &[
    "geolocation", "microphone", "camera", "midi", "encrypted-media", "autoplay",
    "clipboard-write", "display-capture", "fullscreen",
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What a course, account, or group `@context` changes in the base `ENV`.
pub struct ContextEnv {
    pub horizon_account: bool,
    pub theme: Option<super::brand::Theme>,
    pub brand_features: std::collections::HashMap<&'static str, bool>,
    /// `external_tools/_global_nav_menu_items` with this `@context`'s
    /// `required_permissions` grants; `None` uses the shell's (root account).
    pub global_nav_tools: Option<Vec<super::shell::GlobalNavTool>>,
    pub asset_string: String,
    /// `current_user_is_student`.
    pub is_student: bool,
    /// `SETTINGS.enable_content_a11y_checker`.
    pub a11y_checker: bool,
    pub direct_share: bool,
    /// `FEATURES.canvas_k6_theme`, `FEATURES.lti_asset_processor_course`.
    pub k6_theme: Value,
    pub asset_processor_course: Value,
    /// `ACCOUNT_ID`: the account, or the course/group's effective account.
    pub account_id: i64,
    /// `ENV.CONTEXT_TIMEZONE`: `@context.time_zone` (IANA name).
    pub time_zone: String,
    /// The crumbs' `ic-app-crumbs-enhanced-rubrics` class.
    pub enhanced_rubrics: bool,
    pub course: Option<CourseEnv>,
    pub account: Option<AccountEnv>,
    pub group: Option<GroupEnv>,
    /// `current_context`, for a user who can read the context.
    pub current_context: Option<Value>,
    /// `csp_enforced?` for this context (`None` when not enforced).
    pub csp: Option<super::csp::Policy>,
}

pub struct GroupEnv {
    /// `ENV.group_information`: sibling active groups in the same category when
    /// `can_do(group, user, :manage) && group.group_category`. Also renders
    /// `<span id="group-switch-mount-point"></span>` in `#left-side`.
    pub group_information: Option<Vec<Value>>,
}

pub struct CourseEnv {
    /// `IN_PACED_COURSE`.
    pub paced: bool,
    /// `current_user_is_admin`.
    pub is_admin: bool,
    pub ping_url: String,
    /// `IS_LARGE_ROSTER` (`large_roster?`).
    pub large_roster: bool,
    /// The course's `FEATURES`, after `new_math_equation_handling`.
    pub features: Vec<(&'static str, Value)>,
    /// `badge_counts.submissions`; nobody logged in has none.
    pub badge: Option<i32>,
    /// The `ContentParticipationCount` row `set_badge_counts_for` creates or
    /// refreshes. Rails writes it while the layout renders, so
    /// [`super::render`] writes it after its last fallback.
    pub badge_write: Option<super::context::BadgeWrite>,
    /// `@context_enrollment&.observer?`: renders `#observer-picker-mountpoint`.
    pub observer_picker: bool,
    /// `show_blueprint_button?`: `MasterTemplate.is_master_course?`.
    pub master_course: bool,
    /// `load_blueprint_courses_ui`, which the layout runs for every course page.
    pub blueprint: Option<BlueprintUi>,
    /// `@context.elementary_homeroom_course?`.
    pub k5_homeroom: bool,
    /// `@context.elementary_subject_course?`.
    pub k5_subject: bool,
    /// `@context.account.use_classic_font_in_k5?`.
    pub use_classic_font_in_k5: bool,
    /// `@context.horizon_course?`.
    pub horizon: bool,
}

/// A blueprint master or child course, for a user who can manage it.
pub struct BlueprintUi {
    pub is_master: bool,
    /// `ENV.BLUEPRINT_COURSES_DATA`.
    pub data: Value,
}

pub struct AccountEnv {
    pub has_courses: bool,
    pub horizon_locked: Option<bool>,
}

pub struct Inputs<'a> {
    pub session_timezone: Option<&'a str>,
    pub shell: &'a Shell,
    pub assets: &'a Assets,
    /// [`crate::cdn::asset_host`] for this request.
    pub asset_host: Option<&'a str>,
    /// `CanvasSecurity.encryption_key`.
    pub encryption_key: &'a str,
    pub rails_env: &'static str,
    /// `Setting.get("rce_auto_save_max_age_ms", 1.day in ms)`.
    pub rce_auto_save_max_age_ms: i64,
    pub context: Option<&'a ContextEnv>,
    /// `@context` is the user (the page sets `ENV.current_context` to them).
    pub user_context: bool,
    /// `external_tool_display_hash` adds postMessage origins while building top navigation.
    pub top_nav_scopes: Option<&'a Value>,
    /// `page_view_path(@page_view.id, page_view_token: @page_view.token)`.
    pub page_view_update_url: Option<&'a str>,
    pub usage: &'a UsageMetrics,
}

/// `js_env`'s usage metrics keys: `PRE_COOKIE_CONSENT`,
/// `EXPECTED_USAGE_METRICS_BEHAVIOR`, the Pendo keys and OneTrust's domain id.
pub struct UsageMetrics {
    pre_cookie_consent: String,
    expected: &'static str,
    pendo: Option<(String, String)>,
    pub(crate) onetrust_domain_id: Option<String>,
}

impl UsageMetrics {
    /// `load_usage_metrics?`, `load_consented_usage_metrics?` and the block of
    /// `js_env` that reads them, with `should_track_usage`.
    pub async fn load(req: &super::Req, s: &Shell) -> Result<UsageMetrics, crate::api::Fallback> {
        let test = req.ctx.app.test_mode;
        let present = |v: &String| !v.trim().is_empty();
        let private = crate::dynamic_settings::find(None).tree("private");
        let underage = s.potentially_underage();
        let ccn = s.flag(Owner::Root, "cookie_consent_necessary");
        // `DynamicSettings.find(tree: :private)[:pendo_app_id, failsafe: nil]`
        let classic = match s.flag(Owner::Root, "send_usage_metrics") {
            true => private.get_failsafe(None, test, "pendo_app_id").await.filter(present),
            false => None,
        };
        let consented = match classic.is_none() && s.flag(Owner::Root, "send_usage_metrics_after_consent") {
            true => {
                let id = private.get_failsafe(None, test, "pendo_regional_app_id").await.filter(present);
                let env = private
                    .fetch(None, test, "pendo_regional_app_env", Some(Some("io".into())))
                    .await
                    .ok()
                    .flatten()
                    .filter(present);
                id.zip(env)
            }
            false => None,
        };
        let expected = if s.anonymous || underage || (classic.is_none() && consented.is_none()) {
            "no_track_usage"
        } else if classic.is_some() || !ccn {
            "track_usage"
        } else {
            "ask_for_consent"
        };
        let mut pre = if underage { "false" } else { "null" }.to_string();
        let mut onetrust_domain_id = None;
        let pendo = if let Some(key) = classic {
            pre = (!underage).to_string();
            Some((key, "io".to_string()))
        } else if let Some((key, env)) = consented {
            if ccn && !underage {
                let sess = crate::routes::auth::session_cookie::SessionHash::from_ctx(&req.ctx);
                use crate::routes::auth::session_cookie::SessionVal;
                let webview = sess.get("is_mobile_webview");
                if matches!(webview, None | Some(SessionVal::Nil | SessionVal::Bool(false))) && !native_app(req.user_agent.as_deref()) {
                    let host = req.host.split(':').next().unwrap_or_default();
                    let key = if host.ends_with(".beta.instructure.com") {
                        "beta_domain_id"
                    } else if host.ends_with(".instructure.com") {
                        "domain_id"
                    } else {
                        "vanity_domain_id"
                    };
                    let id = match s.root_settings.get("onetrust_consent_domain_id") {
                        Some(v) if !v.is_null() => v.as_str().map(str::to_owned),
                        _ => crate::dynamic_settings::find(Some("onetrust-cookie-consent"))
                            .fetch(None, test, key, None)
                            .await
                            .map_err(|e| e.raised())?,
                    };
                    onetrust_domain_id = id.filter(|id| present(id) && id != "-");
                }
                if webview == Some(&SessionVal::Bool(true)) {
                    pre = match sess.get("mobile_cookie_consent") {
                        Some(SessionVal::Bool(b)) => b.to_string(),
                        Some(v) => v.as_str().unwrap_or_default(),
                        None => String::new(),
                    };
                }
            } else {
                pre = (!underage).to_string();
            }
            Some((key, env))
        } else {
            None
        };
        Ok(UsageMetrics { pre_cookie_consent: pre, expected, pendo, onetrust_domain_id })
    }
}

impl UsageMetrics {
    /// `load_usage_metrics? || load_consented_usage_metrics?`
    pub fn loads(&self) -> bool {
        self.pendo.is_some()
    }
}

/// `native_app?`
fn native_app(user_agent: Option<&str>) -> bool {
    let ua = user_agent.unwrap_or_default().to_ascii_lowercase();
    ["iosteacher", "iosparent", "icanvas", "candroid", "androidparent", "androidteacher"].iter().any(|a| ua.contains(a))
}

pub fn base(i: &Inputs) -> Result<Map<String, Value>, &'static str> {
    let s = i.shell;
    let a = i.assets;
    let hc = s.flag(Owner::User, "high_contrast");
    let variant = s.css_variant(false);
    let hc_variant = s.css_variant(true);
    // `view_context.stylesheet_path`/`path_to_asset`: with the CDN host
    let hosted = |p: String| a.hosted(i.asset_host, p);
    let fonts = hosted(a.css_url("fonts", &variant)?);
    let uuid = s.user.uuid.as_deref().unwrap_or_default();
    let user_flag = |f| s.flag(Owner::User, f);

    let mut features = Map::new();
    for f in SITE_ADMIN_FEATURES {
        features.insert(f.to_string(), json!(s.flag(Owner::SiteAdmin, f)));
    }
    for f in ROOT_ACCOUNT_FEATURES {
        features.insert(f.to_string(), json!(s.flag(Owner::Root, f)));
    }
    // JS_ENV_ROOT_ACCOUNT_SERVICES
    features.insert("account_survey_notifications".into(), json!(s.survey_notifications));
    for f in BRAND_ACCOUNT_FEATURES {
        let on = i.context.and_then(|c| c.brand_features.get(f)).copied()
            .unwrap_or_else(|| s.brand_flags.as_ref().map_or_else(|| s.flag(Owner::Root, f), |b| b[f]));
        features.insert(f.to_string(), json!(on));
    }
    let cx = i.context;
    features.insert("canvas_k6_theme".into(), cx.map_or(Value::Null, |c| c.k6_theme.clone()));
    features.insert("lti_asset_processor_course".into(), cx.map_or(Value::Null, |c| c.asset_processor_course.clone()));

    let mut current_user = json!({
        "id": s.user.id,
        "anonymous_id": base36(s.user.id),
        "display_name": s.user.short_name(),
        "avatar_image_url": (!s.avatar_url.is_empty()).then_some(&s.avatar_url),
        "html_url": format!("{}/about/{}", s.base_url, s.user.id),
        // `User#pronouns`: nil unless the root allows them, translated
        "pronouns": s.user.pronouns.as_deref().filter(|_| s.root_settings.truthy("can_add_pronouns")).map(|p| crate::i18n::pronouns(&s.locale, p)),
    });
    if s.avatars_enabled {
        current_user["avatar_is_fallback"] = json!(s.avatar_is_fallback);
    }
    // `hash[:fake_student] = true if user.fake_student?`
    if s.acting_as().is_some_and(|m| m.student_view_course.is_some()) || s.fake_student() {
        current_user["fake_student"] = json!(true);
    }
    if let Some(email) = &s.email {
        current_user["email"] = json!(email);
    }

    let mut env = Map::new();
    let mut put = |k: &str, v: Value| {
        env.insert(k.to_string(), v);
    };
    put("ASSET_HOST", json!(crate::cdn::host()));
    put("active_brand_config_json_url", json!(s.brand_url_in(cx, a, "json", false)));
    put("active_brand_config", s.brand_in(cx).map_or(Value::Null, |b| b.json.clone()));
    put("confetti_branding_enabled", json!(s.flag(Owner::SiteAdmin, "confetti_branding")));
    put(
        "url_to_what_gets_loaded_inside_the_tinymce_editor_css",
        json!([s.brand_url_in(cx, a, "css", false), hosted(a.css_url("what_gets_loaded_inside_the_tinymce_editor", &variant)?), fonts]),
    );
    put(
        "url_for_high_contrast_tinymce_editor_css",
        json!([s.brand_url_in(None, a, "css", true), hosted(a.css_url("what_gets_loaded_inside_the_tinymce_editor", &hc_variant)?), fonts]),
    );
    // `Rails.application.credentials.dig(:recaptcha_keys, :client_key)`
    let captcha_key = crate::vault::credential("recaptcha_keys", i.rails_env == "test").map_err(|f| f.0)?;
    put("captcha_site_key", json!(captcha_key.as_ref().and_then(|k| k["client_key"].as_str())));
    put("current_user_id", json!(s.user.id));
    put("current_user_global_id", json!(s.global_id(s.user.id).to_string()));
    put("current_user_uuid", json!(uuid));
    put("current_user_usage_metrics_id", json!(hex(&Sha256::digest(uuid.as_bytes()))));
    put("current_user_roles", json!(s.roles()));
    put("current_user_is_student", json!(cx.is_some_and(|c| c.is_student)));
    put("current_user_types", json!(s.account_user_types()));
    put("current_user_disabled_inbox", json!(s.prefs.truthy("disable_inbox")));
    put(
        "current_user_visited_tabs",
        s.visited_tabs.as_ref().map_or(Value::Null, |v| json!(v)),
    );
    put("discussions_reporting", json!(s.flag(Owner::Root, "discussions_reporting")));
    put("files_domain", json!(s.file_host));
    put(
        "group_information",
        cx.and_then(|c| c.group.as_ref())
            .and_then(|g| g.group_information.as_ref())
            .map_or(Value::Null, |v| Value::Array(v.clone())),
    );
    put("DOMAIN_ROOT_ACCOUNT_ID", json!(s.global_id(s.root.id).to_string()));
    put("DOMAIN_ROOT_ACCOUNT_UUID", json!(s.root.uuid));
    put("CAREER_THEME_URL", Value::Null);
    put("CAREER_DARK_THEME_URL", Value::Null);
    put("k12", json!(s.k12()));
    put("help_link_name", s.help_link_name_json.clone());
    put("help_link_icon", s.help_link_icon.clone());
    put("ADA_CHATBOT_ENABLED", json!(s.flag(Owner::Root, "ada_chatbot")));
    put("use_high_contrast", json!(hc));
    put("auto_show_cc", json!(user_flag("auto_show_cc")));
    put("disable_celebrations", json!(user_flag("disable_celebrations")));
    put("disable_keyboard_shortcuts", json!(user_flag("disable_keyboard_shortcuts")));
    put("LTI_LAUNCH_FRAME_ALLOWANCES", json!(FRAME_ALLOWANCES.iter().map(|f| format!("{f} *")).collect::<Vec<_>>()));
    put("DEEP_LINKING_POST_MESSAGE_ORIGIN", json!(s.base_url));
    put("comment_library_suggestions_enabled", json!(false));
    put(
        "SETTINGS",
        json!({
            "open_registration": s.open_registration,
            "collapse_global_nav": s.collapse_global_nav(),
            "release_notes_badge_disabled": false,
            "can_add_pronouns": s.root_settings.truthy("can_add_pronouns"),
            "show_sections_in_course_tray": s.root_settings.not_false("show_sections_in_course_tray"),
            "enable_content_a11y_checker": cx.is_some_and(|c| c.a11y_checker),
            "suppress_assignments": s.root_settings.truthy("suppress_assignments"),
        }),
    );
    put("RAILS_ENVIRONMENT", json!(i.rails_env));
    if s.can_see_dyslexic {
        put("use_dyslexic_font", json!(user_flag("use_dyslexic_font")));
    }
    if let Some(c) = cx.and_then(|c| c.course.as_ref()) {
        put("IN_PACED_COURSE", json!(c.paced));
    }
    if user_flag("disable_alert_timeouts") {
        put("flashAlertTimeout", json!(86_400_000));
    }
    // `@domain_root_account.kill_joy?`
    if s.root_settings.truthy("kill_joy") {
        put("KILL_JOY", json!(true));
    }
    put("DIRECT_SHARE_ENABLED", json!(cx.is_some_and(|c| c.direct_share)));
    put("CAN_VIEW_CONTENT_SHARES", json!(s.non_student_enrollment() || s.account_membership()));
    put("FEATURES", Value::Object(features));
    let u = i.usage;
    put("PRE_COOKIE_CONSENT", json!(u.pre_cookie_consent));
    put("EXPECTED_USAGE_METRICS_BEHAVIOR", json!(u.expected));
    if let Some((app_id, app_env)) = &u.pendo {
        put("PENDO_APP_ID", json!(app_id));
        put("PENDO_APP_ENV", json!(app_env));
    }
    if let Some(id) = &u.onetrust_domain_id {
        put("ONETRUST_CONSENT_DOMAIN_ID", json!(id));
    }
    put("current_user", current_user);
    let course = cx.and_then(|c| c.course.as_ref());
    if let Some(c) = course {
        put("current_user_is_admin", json!(c.is_admin));
    }
    if let Some(url) = i.page_view_update_url {
        put("page_view_update_url", json!(url));
    }
    if course.is_some_and(|c| c.large_roster) {
        put("IS_LARGE_ROSTER", json!(true));
    }
    put("context_asset_string", cx.map_or(Value::Null, |c| json!(c.asset_string)));
    if let Some(c) = course {
        put("ping_url", json!(c.ping_url));
    }
    if let Some(zone) = i.session_timezone.filter(|z| crate::session_sync::supported_timezone(z)) {
        put("TIMEZONE", json!(zone));
        put("CONTEXT_TIMEZONE", json!(zone));
    } else {
        put("TIMEZONE", json!(s.time_zone));
        put("CONTEXT_TIMEZONE", cx.map_or(Value::Null, |c| json!(c.time_zone)));
    }
    let locales = crate::i18n::js_locales(&s.locale);
    put("LOCALES", json!(locales));
    put("BIGEASY_LOCALE", json!(crate::i18n::bigeasy_locale(&s.locale)));
    put("FULLCALENDAR_LOCALE", json!(crate::i18n::fullcalendar_locale(&s.locale)));
    put("MOMENT_LOCALE", json!(crate::i18n::moment_locale(&s.locale)));
    put("rce_auto_save_max_age_ms", json!(i.rce_auto_save_max_age_ms));
    put("K5_USER", json!(s.k5_user));
    let classic_font = match course {
        Some(c) => c.use_classic_font_in_k5,
        None => s.outside_course_observer.as_ref().map_or(s.k5_classic_font, |o| o.k5_classic_font),
    };
    put("USE_CLASSIC_FONT", json!(classic_font));
    put("K5_HOMEROOM_COURSE", json!(course.is_some_and(|c| c.k5_homeroom)));
    put("K5_SUBJECT_COURSE", json!(course.is_some_and(|c| c.k5_subject)));
    put(
        "LOCALE_TRANSLATION_FILE",
        json!(hosted(a.path_to_asset(&format!("javascripts/translations/{}.json", locales[0])))),
    );
    put("ACCOUNT_ID", json!(cx.map_or(s.root.id, |c| c.account_id)));
    let mut mac = Hmac::<Sha512>::new_from_slice(i.encryption_key.as_bytes()).expect("any key length");
    mac.update(uuid.as_bytes());
    put("user_cache_key", json!(hex(&mac.finalize().into_bytes())));
    if s.flag(Owner::Root, "top_navigation_placement") {
        if let Some(scopes) = i.top_nav_scopes {
            put("LTI_TOOL_SCOPES", scopes.clone());
        }
        // The context's tools replace this entry in place when the action's ENV is merged.
        put("top_navigation_tools", json!([]));
    }
    put("horizon_course", json!(course.is_some_and(|c| c.horizon)));
    if let Some(a) = cx.and_then(|c| c.account.as_ref()) {
        put("has_courses", json!(a.has_courses));
        put("horizon_account_locked", json!(a.horizon_locked));
    }
    put(
        "HORIZON_ACCOUNT",
        if let Some(c) = cx.filter(|c| c.course.is_some() || c.account.is_some()) {
            json!(c.horizon_account)
        } else {
            Value::Null
        },
    );
    if let Some(c) = cx.and_then(|c| c.current_context.clone()) {
        put("current_context", c);
    }
    // set after the action's keys, by `use_new_math_equation_handling?`
    if let Some(Value::Object(f)) = env.get_mut("FEATURES") {
        f.insert("new_math_equation_handling".into(), json!(true));
    }
    if s.anonymous {
        // `@current_user&.…` is nil for every user key
        for k in [
            "current_user_id", "current_user_global_id", "current_user_uuid", "current_user_usage_metrics_id",
            "current_user_roles", "current_user_types", "current_user_disabled_inbox", "current_user_visited_tabs",
            "use_high_contrast", "auto_show_cc", "disable_celebrations", "disable_keyboard_shortcuts",
            "comment_library_suggestions_enabled", "CAN_VIEW_CONTENT_SHARES",
        ] {
            env.insert(k.into(), Value::Null);
        }
        env.insert("current_user".into(), json!({}));
        // keep the remaining keys in order (`remove` swaps the last one in)
        env.shift_remove("user_cache_key");
        if let Some(settings) = env.get_mut("SETTINGS").and_then(Value::as_object_mut) {
            settings.insert("collapse_global_nav".into(), Value::Null);
            settings.insert("release_notes_badge_disabled".into(), Value::Null);
        }
    }
    Ok(env)
}

/// `Integer#to_s(36)`.
fn base36(mut n: i64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".into();
    }
    let neg = n < 0;
    let mut out = vec![];
    while n != 0 {
        out.push(DIGITS[(n % 36).unsigned_abs() as usize]);
        n /= 36;
    }
    if neg {
        out.push(b'-');
    }
    out.reverse();
    String::from_utf8(out).expect("ascii")
}

/// `StringifyIds.recursively_stringify_ids`: integer values of `id`,
/// `*_id`, and `*_ids` keys become strings, at every depth.
pub fn stringify_ids(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, val) in m.iter_mut() {
                let lower = k.to_ascii_lowercase();
                if lower == "id" || lower.ends_with("_id") {
                    if val.is_i64() || val.is_u64() {
                        *val = Value::String(val.to_string());
                    }
                } else if lower == "ids" || lower.ends_with("_ids") {
                    if let Value::Array(items) = val {
                        for item in items.iter_mut().filter(|i| i.is_i64() || i.is_u64()) {
                            *item = Value::String(item.to_string());
                        }
                    }
                }
                if val.is_object() || val.is_array() {
                    stringify_ids(val);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(stringify_ids),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base36_matches_ruby() {
        assert_eq!(base36(24791), "j4n");
        assert_eq!(base36(0), "0");
    }

    #[test]
    fn stringifies_id_keys_only() {
        let mut v = json!({"id": 1, "user_id": 2, "ids": [3], "count": 4, "x": [{"course_id": 5}]});
        stringify_ids(&mut v);
        assert_eq!(v, json!({"id": "1", "user_id": "2", "ids": ["3"], "count": 4, "x": [{"course_id": "5"}]}));
    }
}
