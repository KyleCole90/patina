//! `ApplicationController#get_feed_context` refusing a feed code: it sets
//! `@problem` and renders `shared/unauthorized_feed` (400, HTML whatever the
//! feed's format).

use std::future::Future;

use axum::extract::Request;
use axum::http::request::Parts;
use axum::response::Response;

use crate::AppState;
use crate::api::{Call, Fallback};

/// `@problem`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// No enrollment or group membership has the code's uuid.
    MismatchedCode,
    UnpublishedCourse,
    UnpublishedGroup,
    /// No user or context has the code's uuid.
    InvalidCode,
    InvalidParameters,
    PodcastsDisabled,
}

impl Problem {
    fn message(self) -> (&'static str, &'static str) {
        match self {
            Problem::MismatchedCode => (
                "application.errors.mismatched_verification_code",
                "The verification code does not match any currently enrolled user.",
            ),
            Problem::UnpublishedCourse => (
                "application.errors.feed_unpublished_course",
                "Feeds for this course cannot be accessed until it is published.",
            ),
            Problem::UnpublishedGroup => (
                "application.errors.feed_unpublished_group",
                "Feeds for this group cannot be accessed until it is published.",
            ),
            Problem::InvalidParameters => ("application.errors.invalid_feed_parameters", "Invalid feed parameters."),
            Problem::PodcastsDisabled => ("discussion_entries.public_feed.disabled_podcasts_notice", "Podcasts have not been enabled for this topic."),
            Problem::InvalidCode => ("application.errors.invalid_verification_code", "The verification code is invalid."),
        }
    }
}

/// A feed action's refusal: the problem, and whether `@current_user` was
/// cleared (`find_user_from_uuid` found nobody).
pub struct Refused {
    pub problem: Problem,
    pub anonymous: bool,
}

impl From<Problem> for Refused {
    fn from(problem: Problem) -> Refused {
        Refused { problem, anonymous: false }
    }
}

/// The feed replaces the viewer but doesn't log them in or change the session.
pub(super) async fn set_user(req: &mut super::Req, id: i64) -> Result<(), Fallback> {
    use crate::auth::{Login, Source};
    let user = canvas_db::users::find(req.ctx.app.db.default_pool(), id).await?;
    let previous = req.ctx.login.take();
    req.ctx.login = user.map(|user| Login {
        user,
        pseudonym: previous.and_then(|l| l.pseudonym),
        source: Source::Session,
        real: None,
    });
    Ok(())
}

/// [`crate::api::serve`] for a feed action, which answers a refused code
/// with [`render`].
/// `active_tab` is the controller's `before_action` tab, a body class.
pub async fn serve<F, Fut>(app: AppState, req: Request, active_tab: Option<&'static str>, handler: F) -> Response
where
    F: FnOnce(Call) -> Fut,
    Fut: Future<Output = Result<Result<Response, Refused>, Fallback>>,
{
    let (parts, body) = req.into_parts();
    let (again, app2) = (parts.clone(), app.clone());
    crate::api::serve(app, Request::from_parts(parts, body), move |call| async move {
        match handler(call).await? {
            Ok(res) => Ok(res),
            Err(r) => Ok(render(app2, again, r.problem, r.anonymous, active_tab).await),
        }
    })
    .await
}

/// `shared/unauthorized_feed`: a 400 HTML page in the layout. `anonymous`:
/// `find_user_from_uuid` found no user and set `@current_user` to nil.
pub async fn render(
    app: AppState,
    parts: Parts,
    problem: Problem,
    anonymous: bool,
    active_tab: Option<&'static str>,
) -> Response {
    let at = crate::after_write::take_error_at();
    let headers = parts.headers.clone();
    crate::page::serve_error_page(app, parts, axum::body::Bytes::new(), move |mut req| async move {
        // the request's format is ics or atom: nothing calls js_env
        req.html_format = false;
        req.ctx.localized = true;
        if anonymous {
            req.ctx.login = None;
        } else if let Some(user) = at.and_then(|a| a.feed_user) {
            set_user(&mut req, user).await?;
        }
        let shell = match req.ctx.login {
            Some(_) => crate::page::Shell::load(&req).await?,
            None => crate::page::Shell::load_anonymous(&req).await?,
        };
        let l = shell.locale.as_str();
        let user = req.ctx.login.as_ref();
        let url = format!("{}://{}{}", req.scheme, req.host, req.fullpath);
        let esc = crate::redirect::html_escape;
        let (email_label, roles) = match user {
            Some(_) => (
                esc(&crate::i18n::before_label(
                    l,
                    &crate::i18n::t(l, "shared.errors.error_form.labels.email_optional", "Email (optional)", &[]),
                )),
                format!(
                    "\n      <input value=\"{}\" autocomplete=\"off\" type=\"hidden\" name=\"error[user_roles]\" id=\"error_user_roles\" />",
                    esc(&shell.roles().join(","))
                ),
            ),
            None => (
                esc(&crate::i18n::before_label(
                    l,
                    &crate::i18n::t(l, "shared.errors.error_form.labels.email_required", "Email (required)", &[]),
                )),
                String::new(),
            ),
        };
        let email = match user {
            Some(l) => canvas_db::chrome_counts::user_email(req.ctx.app.db.default_pool(), l.user.id).await?.unwrap_or_default(),
            None => String::new(),
        };
        let title = crate::i18n::t(l, "shared.unauthorized_feed.title", "Invalid Feed", &[]);
        let bad_params = esc(&crate::i18n::t(
            l,
            "shared.unauthorized_feed.bad_params",
            "The parameters for the feed you were trying to access are invalid.",
            &[],
        ));
        let (key, default) = problem.message();
        let problem = esc(&crate::i18n::t(l, key, default, &[]));
        let feedback = esc(&crate::i18n::t(
            l,
            "shared.unauthorized_feed.feedback",
            "If you're pretty sure this url was supposed to work, please tell us how you got here by clicking the link below, and we'll look into it.",
            &[],
        ));
        let tell_us = esc(&crate::i18n::t(
            l,
            "shared.unauthorized_feed.links.feedback",
            "Tell us what you were looking for",
            &[],
        ));
        let send_btn = esc(&crate::i18n::t(
            l,
            "shared.errors.error_form.buttons.submit",
            "Send Comments",
            &[],
        ));
        let content = format!(
            r##"<div style="width: 410px; margin-left: auto; margin-right: auto; margin-top: 10px;">
  <h2>{title_esc}</h2>
  <p>{bad_params}
  {problem}
  </p>
  <p>{feedback}</p>
  <a href="#" style="font-size: 1.2em;" class="submit_error_link discussion-topic">{tell_us}</a>
  <form id="submit_error_form" style="display: none;" action="/error_reports" method="POST">
  <input value="404" autocomplete="off" type="hidden" name="error[category]" id="error_category" />
  <input autocomplete="off" type="hidden" name="error[id]" id="error_id" />
  <input value="{url}" autocomplete="off" type="hidden" name="error[url]" id="error_url" />
  <div style="width: 100%; margin: 0px auto;">
    <input value="" type="text" name="error[username]" id="error_username" />
    <textarea style="width: 100%; height: 100px; border: 1px solid #888;" name="error[comments]" id="error_comments">
</textarea>
      {email_label}{roles}
    <input value="{email}" style="border: 1px solid #888;" type="text" name="error[email]" id="error_email" />
  </div>
  <div class="button-container">
    <button type="submit" class="btn">{send_btn}</button>
  </div>
</form>

</div>
"##,
            title_esc = esc(&title),
            url = esc(&url),
            email = esc(&email),
        );
        let page = crate::page::Page {
            title: Some(title),
            js_bundles: vec!["error_form"],
            content,
            // unauthorized_feed renders before anything calls js_env
            js_env_from_view: true,
            active_tab: active_tab.map(Into::into),
            ..crate::page::Page::default()
        };
        let mut page = if let Some(at) = at
            && let Some(layout) = super::error_pages::context_layout(&req, &shell, &headers, at).await?
        {
            layout(page)
        } else {
            page
        };
        // get_feed_context sets @context without get_context's breadcrumbs.
        page.crumbs.clear();
        page.crumb_ids.clear();
        page.context_crumbs = 0;
        let mut res = crate::page::render(&req, &shell, page).await?;
        *res.status_mut() = axum::http::StatusCode::BAD_REQUEST;
        Ok(res)
    })
    .await
}

