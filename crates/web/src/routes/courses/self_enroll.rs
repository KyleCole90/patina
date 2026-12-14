//! `GET /enroll/:self_enrollment_code` (`SelfEnrollmentsController#new`):
//! the self-enrollment page, logged out (login confirmation layout) or in.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::courses_self_enroll as db;
use canvas_policy::facts::Settings;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, Page, Req, Shell, assets};
use crate::redirect::html_escape;

pub async fn new(State(app): State<AppState>, Path(code): Path<String>, req: Request) -> Response {
    let cookie = req.headers().get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    page::serve(app, req, move |r| new_page(r, code, cookie)).await
}

/// `Course#self_enrollment_enabled?`: the course flag and the nearest
/// account `self_enrollment` setting.
fn self_enrollment_enabled(c: &db::EnrollCourse) -> bool {
    enabled(c.self_enrollment, c.sis_source_id.as_deref(), &c.account_settings)
}

/// `Course#self_enrollment_enabled?` from the course's flag, SIS id and
/// account settings chain (child first).
pub(super) fn enabled(self_enrollment: Option<bool>, sis_source_id: Option<&str>, account_settings: &[Option<String>]) -> bool {
    self_enrollment == Some(true) && allowed(account_settings.iter().map(Option::as_deref), sis_source_id.is_some())
}

/// Account#self_enrollment_allowed? walks from the nearest account up.
pub(super) fn allowed<'a>(
    chain: impl Iterator<Item = Option<&'a str>>,
    has_sis_id: bool,
) -> bool {
    for raw in chain {
        let s = Settings::parse(raw);
        let blank = match s.get("self_enrollment") {
            None | Some(yaml_rust2::Yaml::Null) | Some(yaml_rust2::Yaml::Boolean(false)) => true,
            Some(yaml_rust2::Yaml::String(v)) => v.trim().is_empty(),
            _ => false,
        };
        if blank {
            continue;
        }
        return match s.word("self_enrollment") {
            Some("any") => true,
            Some("manually_created") => !has_sis_id,
            _ => false,
        };
    }
    false
}

pub(crate) async fn generate_code(pool: &canvas_db::PgPool) -> Result<Option<String>, Fallback> {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPRTWXY346789";
    for _ in 0..10 {
        // Match Array#sample without giving some letters extra weight.
        let code: String = std::iter::repeat_with(crate::routes::auth::crypto::random_bytes::<8>)
            .flatten()
            .map(usize::from)
            .filter(|&b| b < 256 - 256 % ALPHABET.len())
            .take(6)
            .map(|b| ALPHABET[b % ALPHABET.len()] as char)
            .collect();
        if !canvas_db::courses_rows::self_enrollment_code_exists(pool, &code).await? {
            return Ok(Some(code));
        }
    }
    Ok(None)
}

/// `mt(key, default, course: name)`; `new_page` checked the name with `mt_value`.
fn mt_course(locale: &str, key: &str, default: &str, name: &str) -> String {
    crate::i18n::mt_literal(locale, key, default, &[("course", name)]).unwrap_or_default()
}

async fn new_page(mut req: Req, code: String, cookie: Option<String>) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let root_id = req.ctx.domain_root_account.id;
    // `infer_signup_info`: an unknown code raises RecordNotFound
    let course = db::course_for_code(pool, root_id, &code).await?.ok_or(Fallback::NOT_FOUND)?;
    let name = course.name.clone().unwrap_or_default();
    if crate::i18n::mt_value(&name).is_none() {
        return Err(Fallback("self_enrollments#new markdown course name"));
    }
    let root = canvas_db::accounts_rows::find_account(pool, root_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let settings = Settings::parse(root.settings.as_deref());
    let provider = db::first_provider(pool, root_id).await?;
    let (provider_type, jit, _) = provider.unwrap_or_else(|| ("canvas".into(), Some(false), None));
    // `recaptcha_enabled?`
    // the widget shows with `self_registration_captcha?` alone;
    // `recaptcha_enabled?` also needs the keys
    let captcha = crate::routes::users::recaptcha::self_registration_captcha(&req.ctx, root_id).await?;
    let recaptcha = crate::routes::users::recaptcha::load(&req.ctx, root_id).await?;
    let include_recaptcha = recaptcha.enabled;
    let logged_in = req.ctx.login.is_some();
    // the anonymous redirects to discovery or a delegated login
    let selected = req.params.get("authentication_provider");
    let discover = settings.truthy("auth_discovery_url") && selected.is_none();
    let delegated = !matches!(provider_type.as_str(), "canvas" | "ldap");
    if !logged_in && (discover || (delegated && selected != Some("canvas"))) {
        return crate::routes::auth::login_redirect::unauthorized_to_login(&req, cookie.as_deref())
            .map(crate::routes::auth::login_redirect::no_cache);
    }
    let base = req.base_url();
    let privacy = canvas_db::settings::get(pool, "privacy_policy_url")
        .await?
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "http://www.canvaslms.com/policies/privacy-policy".into());
    let tou = canvas_db::settings::get(pool, "terms_of_use_url")
        .await?
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/acceptable_use_policy".into());
    // `terms_required?` (ensure_terms_for_account saves the default terms)
    let global_req = canvas_db::settings::get(pool, "terms_required").await?.is_none_or(|v| v == "true");
    let acct_req = settings.get("account_terms_required").is_none() || settings.truthy("account_terms_required");
    let now = req.ctx.clock.now_naive();
    let (terms_type, passive) =
        canvas_db::auth_rows::ensure_terms_of_service(pool, root_id, !(global_req && acct_req), now).await?;
    let terms_required = !(terms_type == "no_terms" || passive);

    req.ctx.localized = true;
    let shell = if logged_in { Shell::load(&req).await? } else { Shell::load_anonymous(&req).await? };
    let l = shell.locale.as_str();
    let user_id = req.ctx.login.as_ref().map(|_| shell.user.id);
    let login_label = settings
        .str("login_handle_name")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| crate::i18n::t(l, "authentication_provider.default_login_handle_name", "Email", &[]));

    let enroll_url = format!(
        "{base}/api/v1/courses/{}/enrollments?enrollment%5Bself_enrollment_code%5D={}&amp;enrollment%5Buser_id%5D=self",
        course.id,
        html_escape(&urlencoding_component(&code))
    );
    let privacy_txt = crate::i18n::t(l, "site.view_privacy_policy", "View Privacy Policy", &[]);
    let privacy_link = format!(
        "<a href=\"{}\" target=\"_blank\" class=\"footer-info\">{}</a>",
        html_escape(&privacy),
        html_escape(&privacy_txt)
    );
    let mut js_bundles = vec!["self_enrollment"];
    let concluded = course.workflow_state == "completed" || course.student_end_at.is_some_and(|end| end < now);
    let body = if !self_enrollment_enabled(&course) || concluded || course.is_master {
        let closed = mt_course(
            l,
            "self_enrollments.enrollment_closed.enrollment_is_closed",
            "Enrollment is closed for **%{course}**.",
            &name,
        );
        format!("\n<p>{closed}</p>\n")
    } else if let Some(uid) = user_id
        && db::user_is_student(pool, course.id, uid, true).await?
    {
        let current = course.workflow_state == "available" && db::user_is_student(pool, course.id, uid, false).await?;
        let dash = format!("{base}/");
        let course_url = format!("{base}/courses/{}", course.id);
        if req.params.get("enrolled").is_some_and(|v| !v.is_empty()) {
            let reg_qs = match req.params.get("just_created") {
                Some(v) => format!("?registration_success={}", html_escape(&urlencoding_component(v))),
                None => String::new(),
            };
            let dash = format!("{dash}{reg_qs}");
            let course_url = format!("{course_url}{reg_qs}");
            let enrolled_p = mt_course(
                l,
                "self_enrollments.successfully_enrolled.already_enrolled",
                "You have successfully enrolled in **%{course}**.",
                &name,
            );
            let go_dash = html_escape(&crate::i18n::t(
                l,
                "self_enrollments.successfully_enrolled.buttons.go_to_dashboard",
                "Go to your Dashboard",
                &[],
            ));
            if current {
                let go_course = html_escape(&crate::i18n::t(
                    l,
                    "self_enrollments.successfully_enrolled.buttons.go_to_course",
                    "Go to the Course",
                    &[],
                ));
                format!(
                    "\n\n<div id=\"enroll_form\">\n  <p>{enrolled_p}</p>\n\n    \n    <div class=\"ic-Self-enrollment-footer-modal-layout\">\n      <div class=\"ic-Self-enrollment-footer\">\n        <div class=\"ic-Self-enrollment-footer__Primary\">\n          \n          <a class=\"btn\" href=\"{dash}\" target=\"_top\">{go_dash}</a>\n          <a class=\"btn btn-primary\" href=\"{course_url}\" target=\"_top\">{go_course}</a>\n        </div>\n      </div>\n    </div>\n</div>\n"
                )
            } else {
                let not_avail = html_escape(&crate::i18n::t(
                    l,
                    "self_enrollments.successfully_enrolled.not_available_yet",
                    "We'll send you an email shortly before the course begins.",
                    &[],
                ));
                format!(
                    "\n\n<div id=\"enroll_form\">\n  <p>{enrolled_p}</p>\n\n    <p>{not_avail}</p>\n    <div class=\"ic-Self-enrollment-footer-modal-layout\">\n      <div class=\"ic-Self-enrollment-footer\">\n        <div class=\"ic-Self-enrollment-footer__Primary\">\n          \n          <a class=\"btn btn-primary\" href=\"{dash}\" target=\"_top\">{go_dash}</a>\n        </div>\n      </div>\n    </div>\n</div>\n"
                )
            }
        } else {
            let already_p = mt_course(
                l,
                "self_enrollments.already_enrolled.already_enrolled",
                "You are already enrolled in **%{course}**.",
                &name,
            );
            let go_dash = html_escape(&crate::i18n::t(
                l,
                "self_enrollments.already_enrolled.buttons.go_to_dashboard",
                "Go to your Dashboard",
                &[],
            ));
            let buttons = if current {
                let go_course = html_escape(&crate::i18n::t(
                    l,
                    "self_enrollments.already_enrolled.buttons.go_to_course",
                    "Go to the Course",
                    &[],
                ));
                format!(
                    "          <a class=\"btn\" href=\"{dash}\" target=\"_top\">{go_dash}</a>\n          <a class=\"btn btn-primary\" href=\"{course_url}\" target=\"_top\">{go_course}</a>\n"
                )
            } else {
                format!("          <a class=\"btn btn-primary\" href=\"{dash}\" target=\"_top\">{go_dash}</a>\n")
            };
            format!(
                "\n\n<div id=\"enroll_form\" class=\"ic-Self-enrollment-form\">\n  <p>{already_p}</p>\n\n  <div class=\"ic-Self-enrollment-footer-modal-layout\">\n    <div class=\"ic-Self-enrollment-footer\">\n      <div class=\"ic-Self-enrollment-footer__Primary\">\n{buttons}      </div>\n    </div>\n  </div>\n\n</div>\n"
            )
        }
    } else if let Some(limit) = course.self_enrollment_limit
        && db::self_enrolled_count(pool, course.id).await? >= i64::from(limit)
    {
        let full = mt_course(
            l,
            "self_enrollments.course_full.class_full",
            "Enrollment has filled up for **%{course}**. We apologize for the inconvenience.",
            &name,
        );
        format!("\n<div id=\"enroll_form\">\n  <p>{full}</p>\n</div>")
    } else if logged_in {
        let starting = mt_course(
            l,
            "self_enrollments.confirm_enrollments.getting_started",
            "You are enrolling in **%{course}**",
            &name,
        );
        let cta = html_escape(&crate::i18n::t(
            l,
            "self_enrollments.confirm_enrollments.buttons.enroll_in_course",
            "Enroll in Course",
            &[],
        ));
        format!(
            "\n\n<form action=\"{enroll_url}\" method=\"post\" class=\"ic-Self-enrollment-form\" id=\"enroll_form\">\n  <input type=\"hidden\" name=\"initial_action\" value=\"enroll\">\n  <div>{starting}</div>\n  <div class=\"ic-Self-enrollment-footer-modal-layout\">\n\n    <div class=\"ic-Self-enrollment-footer\">\n      <div class=\"ic-Self-enrollment-footer__Secondary\">\n        {privacy_link}\n      </div>\n      <div class=\"ic-Self-enrollment-footer__Primary\">\n        <button class=\"btn btn-primary\" type=\"submit\">\n          {cta}\n        </button>\n      </div>\n    </div>\n\n  </div>\n</form>\n"
        )
    } else if jit == Some(true) {
        let label = html_escape(&login_label);
        let terms = if terms_required {
            js_bundles.push("terms_of_service_modal");
            let agree = crate::i18n::t_wrapped(
                l,
                "",
                "I agree to the *Acceptable Use Policy*.",
                &[],
                &["<span class=\"terms_of_service_link\">\\1</span>"],
            );
            format!(
                "\n        <div class=\"ic-Checkbox-group\">\n          <div class=\"ic-Form-control ic-Form-control--checkbox\">\n            <input type=\"checkbox\" id=\"selfEnrollmentAuthRegLoginAgreeTerms\" name=\"user[terms_of_use]\" value=\"1\">\n            <label class=\"ic-Label\" for=\"selfEnrollmentAuthRegLoginAgreeTerms\">{agree}</label>\n          </div>\n        </div>\n"
            )
        } else {
            "\n".into()
        };
        // `self_registration_captcha?` alone gates the widget
        let terms = if captcha {
            format!("{terms}        <div class=\"control-group\">\n          <div class=\"controls\">\n            <div class=\"g-recaptcha\"></div>\n          </div>\n        </div>\n")
        } else {
            terms
        };
        let starting = mt_course(
            l,
            "self_enrollments.authenticate_or_register.getting_started",
            "You are enrolling in **%{course}**.",
            &name,
        );
        let prompt = html_escape(&crate::i18n::t_inferred(
            l,
            "Please enter your %{label_name}:",
            &[("label_name", &login_label)],
        ));
        let new_user = html_escape(&crate::i18n::t(
            l,
            "self_enrollments.authenticate_or_register.new_user",
            "I am a new user",
            &[],
        ));
        let existing_user = html_escape(&crate::i18n::t(
            l,
            "self_enrollments.authenticate_or_register.existing_user",
            "I already have a %{institution_name} login",
            &[("institution_name", &short_name(&root))],
        ));
        let password_l = html_escape(&crate::i18n::t(
            l,
            "self_enrollments.authenticate_or_register.labels.password",
            "Password",
            &[],
        ));
        let name_l = html_escape(&crate::i18n::t(
            l,
            "self_enrollments.authenticate_or_register.labels.name",
            "Full Name",
            &[],
        ));
        let cta = html_escape(&crate::i18n::t(
            l,
            "self_enrollments.authenticate_or_register.buttons.enroll_in_course",
            "Enroll in Course",
            &[],
        ));
        format!(
            "\n\n<form action=\"{enroll_url}\" method=\"post\" id=\"enroll_form\" class=\"ic-Self-enrollment-form\">\n  <div>{starting}</div>\n  <p>{prompt}</p>\n  <input type=\"hidden\" name=\"user[initial_enrollment_type]\" value=\"student\">\n  <div class=\"ic-Form-group ic-Form-group--horizontal\">\n    <div class=\"ic-Form-control\" id=\"email_info\">\n      <label class=\"ic-Label\" for=\"student_email\">{label}</label>\n      <input type=\"text\" class=\"ic-Input\" id=\"student_email\" name=\"pseudonym[unique_id]\" placeholder=\"{label}\">\n    </div>\n    <div class=\"ic-Form-control ic-Form-control--radio\" id=\"initial_action\">\n      <div class=\"ic-Radio\">\n        <input id=\"selfEnrollmentAuthRegCreate\" type=\"radio\" name=\"initial_action\" value=\"create\">\n        <label for=\"selfEnrollmentAuthRegCreate\" class=\"ic-Label\">{new_user}</label>\n      </div>\n      <div class=\"ic-Radio\">\n        <input id=\"selfEnrollmentAuthRegLogin\" type=\"radio\" name=\"initial_action\" value=\"log_in\">\n        <label for=\"selfEnrollmentAuthRegLogin\" class=\"ic-Label\">\n          {existing_user}\n        </label>\n      </div>\n    </div>\n    <div class=\"user_info\" id=\"log_in_user_info\" style=\"display: none;\">\n      <div class=\"ic-Form-control\">\n        <label class=\"ic-Label\" for=\"student_password\">{password_l}</label>\n        <input class=\"ic-Input\" type=\"password\" id=\"student_password\" name=\"pseudonym[password]\">\n      </div>\n    </div>\n    <div class=\"user_info\" id=\"create_user_info\" style=\"display: none;\">\n      <div class=\"ic-Form-control\">\n        <label class=\"ic-Label\" for=\"student_name\">{name_l}</label>\n        <input class=\"ic-Input\" type=\"text\" id=\"student_name\" name=\"user[name]\">\n      </div>{terms}    </div>\n  </div>\n  <div class=\"ic-Self-enrollment-footer\">\n    <div class=\"ic-Self-enrollment-footer__Secondary\">\n      {privacy_link}\n    </div>\n    <div class=\"ic-Self-enrollment-footer__Primary\">\n      <button class=\"btn btn-primary\" style=\"visibility: hidden\" id=\"submit_button\" type=\"submit\">{cta}</button>\n    </div>\n  </div>\n</form>\n"
        )
    } else {
        let label = html_escape(&login_label);
        let starting = mt_course(
            l,
            "self_enrollments.authenticate.getting_started",
            "You are enrolling in **%{course}**.",
            &name,
        );
        let prompt = html_escape(&crate::i18n::t_inferred(
            l,
            "Please enter your %{label_name} and password:",
            &[("label_name", &login_label)],
        ));
        let password_l = html_escape(&crate::i18n::t(
            l,
            "self_enrollments.authenticate.labels.password",
            "Password",
            &[],
        ));
        let cta = html_escape(&crate::i18n::t(
            l,
            "self_enrollments.authenticate.buttons.enroll_in_course",
            "Enroll in Course",
            &[],
        ));
        format!(
            "\n\n<form action=\"{enroll_url}\" method=\"post\" id=\"enroll_form\" class=\"ic-Self-enrollment-form\">\n  <div>{starting}</div>\n\n  <p>{prompt}</p>\n  <input type=\"hidden\" name=\"initial_action\" value=\"log_in\">\n\n  <div class=\"ic-Form-control\" id=\"email_info\">\n    <label class=\"ic-Label\" for=\"student_email\">{label}</label>\n    <input type=\"text\" class=\"ic-Input\" id=\"student_email\" name=\"pseudonym[unique_id]\">\n  </div>\n\n  <div class=\"ic-Form-control\">\n    <label class=\"ic-Label\" for=\"student_password\">{password_l}</label>\n    <input type=\"password\" id=\"student_password\" class=\"ic-Input\" name=\"pseudonym[password]\">\n  </div>\n\n  <div class=\"ic-Self-enrollment-footer-modal-layout\">\n    <div class=\"ic-Self-enrollment-footer\">\n      <div class=\"ic-Self-enrollment-footer__Secondary\">\n        {privacy_link}\n      </div>\n      <div class=\"ic-Self-enrollment-footer__Primary\">\n        <button class=\"btn btn-primary\" type=\"submit\">{cta}</button>\n      </div>\n    </div>\n  </div>\n</form>\n"
        )
    };

    let title = crate::i18n::t(l, "self_enrollments.new.titles.course_enrollment", "Enroll in %{course}", &[("course", &name)]);
    let mut content = String::with_capacity(body.len() + 1024);
    if logged_in {
        content.push_str("\n\n<div\n  id=\"modal-box\"\n  \n>\n  \n");
    } else {
        let logo = assets::get()
            .ok()
            .and_then(|a| a.url_for("images/login/canvas-logo@2x.png"))
            .unwrap_or_else(|| "/images/login/canvas-logo@2x.png".to_string());
        content.push_str(&format!(
            "\n\n<div\n  id=\"modal-box\"\n  class=\"ic-Login-confirmation\"\n>\n    <header class=\"ic-Login-confirmation__header\">\n      <img class=\"ic-Login-confirmation__logo\" alt=\"Canvas by Instructure\" src=\"{}\" />\n    </header>\n    <div class=\"ic-Login-confirmation__content\">\n",
            html_escape(&logo)
        ));
    }
    content.push_str(&format!(
        "    <h2 class=\"ic-Login-confirmation__headline\">\n      {}\n    </h2>\n      ",
        html_escape(&title)
    ));
    content.push_str(&body);
    content.push_str(if logged_in { "\n  \n  \n</div>\n" } else { "\n  </div>\n  \n</div>\n" });

    let mut env = Map::new();
    env.insert("PASSWORD_POLICY".into(), crate::routes::users::password_policy_json(root.settings.as_deref()));
    let mb = |v: Option<i64>, d: i64| v.map_or(d, |b| b / 1_000_000);
    env.insert(
        "ACCOUNT".into(),
        json!({
            "id": root.id.to_string(),
            "name": root.name,
            "parent_account_id": null,
            "root_account_id": null,
            "workflow_state": root.workflow_state,
            "uuid": root.uuid,
            "default_storage_quota_mb": mb(root.default_storage_quota, 500),
            "default_user_storage_quota_mb": mb(root.default_user_storage_quota, 50),
            "default_group_storage_quota_mb": mb(root.default_group_storage_quota, 50),
            "default_time_zone": crate::time_parse::account_zone(root.default_time_zone.as_deref()).iana,
            "course_template_id": root.course_template_id,
            "registration_settings": {
                "login_handle_name": login_label,
                "require_email": settings.truthy("require_email_for_registration"),
            },
            "terms_required": terms_required,
            "terms_of_use_url": tou,
            "privacy_policy_url": privacy,
            "recaptcha_key": recaptcha.site_key.clone(),
        }),
    );
    env.insert("SELF_ENROLLMENT_OPTIONS".into(), json!({ "confirmEnrollmentUrl": Value::Null }));
    let page = if logged_in {
        Page { title: Some(title), js_bundles, css_bundles: vec!["self_enrollment"], env, content, include_recaptcha, ..Page::default() }
    } else {
        Page {
            title: Some(title),
            js_bundles,
            css_bundles: vec!["self_enrollment", "login"],
            no_headers: true,
            body_classes: vec!["full-width", "body--login-confirmation"],
            env,
            content,
            include_recaptcha,
            ..Page::default()
        }
    };
    page::render(&req, &shell, page).await
}

/// `Account#short_name`: the name.
fn short_name(root: &canvas_db::accounts_rows::AccountRow) -> String {
    root.name.clone().unwrap_or_default()
}

/// `url_for`'s query escaping (`CGI.escape`) of a self-enrollment code.
fn urlencoding_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
