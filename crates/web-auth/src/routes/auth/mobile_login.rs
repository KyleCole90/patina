//! `login/canvas/mobile_login.html.erb` in the `mobile_auth` layout:
//! `maybe_render_mobile_login` for a phone or tablet browser (or
//! `?mobile`) when the new login UI is off.

use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use super::login_pages::html_escape;
use crate::api::Fallback;
use crate::page::{Req, Shell, assets};

/// `mobile_device?`: `params[:mobile]` or `/ipod|iphone|ipad|Android/i`.
pub(super) fn mobile_device(headers: &axum::http::HeaderMap, mobile_param: bool) -> bool {
    let ua = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    mobile_param || ["ipod", "iphone", "ipad", "android"].iter().any(|m| ua.contains(m))
}

pub(super) struct Form<'a> {
    /// `login_handle_name_with_inference`
    pub login_handle_name: &'a str,
    /// `params[:login_hint] || params[:pseudonym_session][:unique_id]`
    pub unique_id: &'a str,
    /// `forgot_password_external_url` unless `params[:canvas_login]`
    pub forgot_password_url: Option<&'a str>,
    pub action: &'a str,
    pub error: Option<&'a str>,
    pub self_registration: Option<&'a str>,
    pub extra_env: serde_json::Map<String, Value>,
    /// the masked token `form_for` adds while forgery protection is on
    pub csrf: Option<&'a str>,
}

pub(super) async fn render(req: &Req, shell: &Shell, form: Form<'_>) -> Result<Response, Fallback> {
    let locale = &shell.locale;
    let t = |key: &str, default: &str| {
        html_escape(&crate::i18n::t(locale, &format!("login.canvas.mobile_login.{key}"), default, &[]))
    };
    let ti = |default: &str| html_escape(&crate::i18n::t_inferred(locale, default, &[]));
    let theme = html_escape(shell.brand.as_ref().and_then(|b| b.value("ic-brand-primary")).unwrap_or("#2B7ABC"));
    let a = assets::get().map_err(Fallback)?;
    // `raw js_env.to_json`: the global keys, ids as numbers
    let mut env = crate::page::layout::json_env(req, shell, None).await?;
    // global ids as numbers: no `StringifyIds` as in the application layout
    for k in ["DOMAIN_ROOT_ACCOUNT_ID", "current_user_global_id"] {
        if let Some(n) = env.get(k).and_then(Value::as_str).and_then(|v| v.parse::<i64>().ok()) {
            env.insert(k.into(), serde_json::json!(n));
        }
    }
    env.extend(form.extra_env);
    let env = crate::page::layout::json_for_html(&Value::Object(env));
    let variant = shell.css_variant(false);
    // the asset tag helpers put the CDN host on bucket files
    let asset_host = crate::cdn::asset_host(&req.scheme);
    let hosted = |p: String| a.hosted(asset_host.as_deref(), p);
    let brand_css = hosted(crate::cdn::tag_source("stylesheets", shell.brand_url(a, "css", false)));
    let common_css = hosted(a.css_url("common", &variant).map_err(Fallback)?);
    let mut css = format!(r#"<link rel="stylesheet" href="{}" media="screen" />"#, hosted(a.css_url("mobile_auth", &variant).map_err(Fallback)?));
    if std::env::var("DISABLE_CSS_TRANSITIONS").as_deref().unwrap_or("1") == "1" && req.ctx.app.test_mode {
        css.push_str(&format!(
            r#"<link rel="stylesheet" href="{}" media="screen" />"#,
            hosted(a.css_url("disable_transitions", &variant).map_err(Fallback)?)
        ));
    }
    let mut head_js: String = [
        hosted(crate::cdn::tag_source("javascripts", shell.brand_url(a, "js", false))),
        a.tag_path(&req.scheme, &format!("timezone/{}.js", shell.time_zone)),
        a.tag_path(&req.scheme, &format!("timezone/{}.js", crate::i18n::bigeasy_locale(&shell.locale))),
    ]
    .into_iter()
    .map(|s| format!(r#"<script src="{}" defer="defer"></script>"#, crate::cdn::tag_source("javascripts", s)))
    .collect();
    let moment = crate::i18n::moment_locale(locale);
    if moment != "en" {
        for s in a.scripts_for(&format!("moment/locale/{moment}")).into_iter().map(hosted).map(|s| crate::cdn::tag_source("javascripts", s)) {
            head_js.push_str(&format!(r#"<script src="{s}" defer="defer"></script>"#));
        }
    }
    let entries: String = a
        .entries()
        .into_iter()
        .map(hosted)
        .map(|s| crate::cdn::tag_source("javascripts", s))
        .map(|s| format!(r#"<script src="{s}" crossorigin="anonymous" defer="defer"></script>"#))
        .collect();

    let handle = html_escape(form.login_handle_name);
    let email = crate::i18n::t(locale, "authentication_provider.default_login_handle_name", "Email", &[]);
    let input_type = if form.login_handle_name == email { "email" } else { "text" };
    let token = form.csrf.map_or(String::new(), |t| {
        format!(r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#, html_escape(t))
    });
    let utf8 = r#"<input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />"#;
    let forgot_text = t("dont_know_password", "Forgot Password?");
    let forgot = match form.forgot_password_url {
        Some(url) => format!(r#"  <a class="forgot-password" href="{}">{forgot_text}</a>"#, html_escape(url)),
        None => format!(r#"  <a tabindex="0" role="link" class="forgot-password flip-to-back">{forgot_text}</a>"#),
    };
    let register = match form.self_registration {
        Some("observer") => format!(r##"
    <div id='coenrollment_link' class='enrollment_link'>
      <div class="ic-Login__banner-title">
        {}
      </div>
      <a class="ic-Login__link ic-Login__register-banner ic-Login__banner-subtitle" data-template="newParentDialog" data-path="/users" href="#">
        {}
</a>    </div>
"##, ti("Parent of a Canvas User?"), ti("Create Account")),
        Some(_) => format!(r#"
    <div class='enrollment_link'>
      <a id="register_link" class="ic-Login__link ic-Login__register-banner" href="/register_from_website">
        <div class="ic-Login__banner-title">
          {}
        </div>
        <div class="ic-Login__banner-subtitle">
          {}
        </div>
</a>    </div>
"#, ti("Need a Canvas Account?"), ti("Click Here, It's Free!")),
        None => String::new(),
    };

    let (error_script, error_message) = match form.error {
        Some(error) => {
            let alert = crate::i18n::t_inferred(locale, "Error logging in: %{error_msg}", &[("error_msg", error)]);
            (
                format!("            msg = '{}'\n            setTimeout(showMessage, 1500)\n            if (email) email.focus()\n", html_escape(&alert)),
                format!(r#"    <div aria-hidden="true" class="error">{}</div>
"#, html_escape(error)),
            )
        }
        None => (String::new(), String::new()),
    };
    let deferred = canvas_db::settings::get(req.ctx.app.db.default_pool(), "deferred_js_bundles")
        .await?
        .unwrap_or_default();
    let bundles = if crate::page::layout::defer_js_bundle(&deferred, "mobile_login") {
        "window.deferredBundles"
    } else {
        "window.bundles"
    };
    let html = format!(
        r##"
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <title>{title}</title>
  
  <meta name="HandheldFriendly" content="True">
  <meta name="apple-mobile-web-app-capable" content="yes" />
  <meta name="apple-mobile-web-app-status-bar-style" content="black">
  <meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=0"/>
  <meta name="description" content="Official Login page for Canvas student login, School Search Canvas, Canvas Network, Canvas Community, and Canvas Free For Teacher accounts." />

  <link rel="stylesheet" href="{brand_css}" media="all" />
  <link rel="stylesheet" href="{common_css}" media="all" />

  <script>
    ENV = {env};
  </script>

  {css}
  

  <meta name="theme-color" content="{theme}">
  {head_js}
  {entries}
<script>
//<![CDATA[
({bundles} || ({bundles} = [])).push('mobile_login');
//]]>
</script>
</head>

<body>
  <div id="f1_container">
    <div id="f1_card">
      


  <div class="mobileLogin-Header">
    <span class="screenreader-only">
      {canvas}
      <script type="text/javascript">
        window.onload = function() {{
          var msg
          var email = document.querySelector('[placeholder="Email"]')
          function showMessage() {{
            var elt = document.querySelector('span#screenreader-errormsg')
            if (elt) elt.innerText = msg
          }}
{error_script}        }}
      </script>
      <span aria-live="assertive" id="screenreader-errormsg"></span>
    </span>
  </div>
<form id="login_form" class="front face" novalidate="novalidate" autocomplete="off" action="{action}" accept-charset="UTF-8" method="post">{utf8}{token}

  <div class="ic-Form-control">
    <input
      class="ic-Input"
      autocomplete="off"
      autocorrect="off"
      placeholder="{handle}"
      type="{input_type}"
      name="pseudonym_session[unique_id]"
      value="{unique_id}" />
  </div>
  <div class="ic-Form-control">
    <input
      class="ic-Input"
      type="password"
      name="pseudonym_session[password]"
      autocomplete="off"
      autocorrect="off"
      placeholder="{password}" />
  </div>
  <button
    type="submit"
    class="Button Button--primary Button--block">{log_in}
  </button>

{error_message}
  <div class="forgotBlock">
    {forgot}
  </div>
</form><form id="forgot_password_form" class="back face" autocomplete="off" action="/forgot_password" accept-charset="UTF-8" method="post">{utf8}{token}
  <div class="ic-Form-control">
    <label for="pseudonym_session_unique_id_forgot" class="screenreader-only">{instructions}</label>
    <input
      class="ic-Input"
      autocomplete="off"
      autocorrect="off"
      type="{input_type}"
      name="pseudonym_session[unique_id_forgot]"
      value=""
      placeholder="{handle}"
      id="pseudonym_session_unique_id_forgot" />
  </div>
  <button
    type="submit"
    class="Button Button--primary Button--block request-password-button"
    data-text-while-loading="{sending}"
    data-text-when-loaded="{sent}"
    data-text-on-error="{error}"
  >
    {request_password}
  </button>
  <div class="forgotBlock">
    <a tabindex="0" role="link" class="flip-to-front">{back}</a>
  </div>
</form>
{register}
    </div>
  </div>
  <script>
    // https://gist.github.com/1183357
    //scroll to top, hide address bar on mobile devices - 1 for android, 0 for the rest
    (function( win ){{
      var doc = win.document;

      // If there's a hash, or addEventListener is undefined, stop here
      if( !location.hash || !win.addEventListener ){{

        //scroll to 1
        window.scrollTo( 0, 1 );
        var scrollTop = 1,
          getScrollTop = function(){{
            return "scrollTop" in doc.body ? doc.body.scrollTop : 1;
          }},

          //reset to 0 on bodyready, if needed
          bodycheck = setInterval(function(){{
            if( doc.body ){{
              clearInterval( bodycheck );
              scrollTop = getScrollTop();
              win.scrollTo( 0, scrollTop === 1 ? 0 : 1 );
            }}
          }}, 15 );

        win.addEventListener( "load", function(){{
          setTimeout(function(){{
            //at load, if user hasn't scrolled more than 20 or so...
            if( getScrollTop() < 20 ){{
              //reset to hide addr bar at onload
              win.scrollTo( 0, scrollTop === 1 ? 0 : 1 );
            }}
          }}, 0);
        }}, false );
      }}

    }})( this );
  </script>
  
  
</body>
</html>
"##,
        title = html_escape(&crate::i18n::t(locale, "layouts.mobile_auth.log_in_to_canvas", "Canvas Login | Instructure", &[])),
        canvas = ti("Canvas by Instructure"),
        action = html_escape(form.action),
        unique_id = html_escape(form.unique_id),
        password = t("password", "Password"),
        log_in = t("log_in", "Log In"),
        instructions = html_escape(&crate::i18n::t(
            locale, "login.canvas.mobile_login.login_handle",
            "Enter your %{login_handle_name} and we'll send you a link to change your password.",
            &[("login_handle_name", form.login_handle_name)],
        )),
        sending = t("sending", "Sending..."),
        sent = t("sent", "Sent!"),
        error = t("error", "An error occurred, please try again later."),
        request_password = t("buttons.request_password", "Request Password"),
        back = t("back_to_login", "Back to Login"),
    );
    let mut res = html.into_response();
    let h = res.headers_mut();
    let mut set = |k: &'static str, v: &str| {
        if let Ok(v) = HeaderValue::from_str(v) {
            h.insert(k, v);
        }
    };
    set("content-type", "text/html; charset=utf-8");
    set("cache-control", "no-store");
    set("pragma", "no-cache");
    set("x-content-type-options", "nosniff");
    set("x-xss-protection", "1; mode=block");
    set("x-download-options", "noopen");
    set("x-permitted-cross-domain-policies", "none");
    set("referrer-policy", "no-referrer-when-downgrade");
    if !shell.anonymous {
        set("x-canvas-user-id", &shell.global_id(shell.user.id).to_string());
    }
    let csp = shell.root_csp.as_ref().map_or("", |c| c.header.as_str());
    set("content-security-policy", &format!("{csp}frame-ancestors 'self' {};", shell.default_host));
    let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    let _ = getrandom::fill(&mut pad);
    let masked = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
    if let Ok(v) = HeaderValue::from_str(&crate::session::csrf_set_cookie(&masked)) {
        h.append(header::SET_COOKIE, v);
    }
    Ok(res)
}
