//! Rails locale selection and translation for API actions.

/// `config/locales/*.yml` (`I18n.available_locales`), plus `en`.
const AVAILABLE: &[&str] = &[
    "ar", "ca", "cy", "da", "da-x-k12", "de", "el", "en", "en-AU", "en-CA", "en-GB", "es", "es-ES", "fa", "fi",
    "fr", "fr-CA", "ga", "he", "hi", "ht", "hu", "hy", "id", "is", "it", "ja", "ko", "mi", "ms", "nb",
    "nb-x-k12", "nl", "nn", "pl", "pt", "pt-BR", "ru", "sl", "sv", "sv-x-k12", "th", "tr", "uk", "vi",
    "zh-Hans", "zh-Hant",
];

/// `I18n.locale_available?`.
pub fn available(locale: &str) -> bool {
    AVAILABLE.contains(&locale)
}

/// `LocaleSelection.locales_with_aliases`: each available locale, plus the
/// `aliases` `locales.yml` gives (`zh-CN`, `zh-TW`) with what they stand for.
pub fn with_aliases() -> impl Iterator<Item = (&'static str, &'static str)> {
    AVAILABLE.iter().map(|l| (*l, *l)).chain([("zh-CN", "zh-Hans"), ("zh-TW", "zh-Hant")])
}

/// The course's own locale is the first source `infer_locale` asks: when it
/// is an available locale, it wins, and no later source (user, account,
/// browser, with its `browser_locale` save) runs. An action whose JSON has
/// no translated text then answers the same as in English.
pub fn course_locale_wins(locale: Option<&str>) -> bool {
    locale.is_some_and(|l| AVAILABLE.contains(&l))
}

/// [`course_locale_wins`] for the request's `:course_id`, when a user is
/// logged in (the actions that use it answer 401 first otherwise).
pub async fn course_locale_wins_for(call: &super::Call, raw_course: &str) -> Result<bool, super::Fallback> {
    Ok(course_locale_for(call, raw_course).await?.is_some())
}

/// The home crumb's pass of the localizer: `add_crumb` in
/// `ApplicationController` runs before `get_context`, so its `I18n.t`
/// infers the locale without the context, and the browser source saves
/// `browser_locale` even where the course's locale then wins. Run once a
/// context's locale has settled.
async fn crumb_pass(call: &super::Call) -> Result<(), super::Fallback> {
    if call.ctx.login.is_none() {
        return Ok(());
    }
    infer(&call.ctx, Context::None).await.map(drop)
}

/// The context `get_context` found, as `infer_locale` reads it.
#[derive(Clone, Copy, Debug)]
pub enum Context<'a> {
    /// No context: the home crumb's pass, or an action without one.
    None,
    /// A course's own `locale` and its `account_id`.
    Course(Option<&'a str>, i64),
    /// An account, by id.
    Account(i64),
}

/// One pass of `infer_locale(context:, user: not_fake_student_user,
/// root_account:, session_locale:, accept_language:)`, with the browser
/// source's `browser_locale` save.
pub async fn infer(ctx: &crate::ctx::Ctx, context: Context<'_>) -> Result<String, super::Fallback> {
    let pool = ctx.app.db.default_pool();
    // `not_fake_student_user`: `@current_user.fake_student? ? logged_in_user : @current_user`
    let user = match ctx.login.as_ref() {
        None => None,
        Some(login) => {
            let id = match login.real.as_ref() {
                Some(real) if crate::auth::is_fake_student(pool, login.user.id).await? => real.user.id,
                _ => login.user.id,
            };
            canvas_db::users::profile(pool, id).await?
        }
    };
    let root = canvas_db::serializer_rows::accounts_with_chain(pool, &[ctx.domain_root_account.id]).await?;
    let root_locale = root.iter().find(|a| a.id == ctx.domain_root_account.id).and_then(|a| a.default_locale.as_deref());
    let (course, account) = match context {
        Context::None => (None, None),
        Context::Course(l, a) => (Some((l, a)), None),
        Context::Account(a) => (None, Some(a)),
    };
    let u = user.as_ref().map(|u| (u.id, u.locale.as_deref(), u.browser_locale.as_deref()));
    let (locale, save) =
        crate::page::locale::sources(ctx, ctx.accept_language.as_deref(), course, account, u, root_locale)
            .await?;
    if let (Some(l), Some(u)) = (save, user.as_ref()) {
        // write-safety: Rails' rerun finds browser_locale already set
        crate::routes::users::user_save::set_browser_locale(pool, u.id, &l, ctx.clock.now_naive()).await?;
    }
    Ok(locale)
}

tokio::task_local! {
    // Like ApplicationController#set_locale, nested actions restore their
    // caller's locale and concurrent requests never share a selection.
    static ACTION_LOCALE: std::cell::Cell<&'static str>;
}

pub fn current() -> &'static str {
    ACTION_LOCALE.try_with(std::cell::Cell::get).unwrap_or("en")
}

pub(super) async fn with_locale(
    anonymous: bool,
    action: impl std::future::Future<Output = Result<axum::response::Response, super::Fallback>>,
) -> Result<axum::response::Response, super::Fallback> {
    ACTION_LOCALE.scope(std::cell::Cell::new("en"), async {
        let response = action.await?;
        if anonymous {
            // anonymous_401 resolves the public action's context separately.
            return Ok(response);
        }
        localized(response, Some(current())).await
    }).await
}

/// Run the home crumb's pass (including browser_locale), then let the
/// action's context choose the language for subsequent translations.
pub async fn select(ctx: &crate::ctx::Ctx, context: Context<'_>) -> Result<&'static str, super::Fallback> {
    let crumb = infer(ctx, Context::None).await?;
    let locale = match context {
        Context::None => crumb,
        _ => infer(ctx, context).await?,
    };
    let selected = AVAILABLE.iter().copied().find(|&l| l == locale).unwrap_or("en");
    let _ = ACTION_LOCALE.try_with(|slot| slot.set(selected));
    Ok(selected)
}

/// Compatibility entry point for actions that previously required English.
pub async fn english(ctx: &crate::ctx::Ctx, context: Context<'_>) -> Result<(), super::Fallback> {
    select(ctx, context).await.map(drop)
}

/// ApplicationController requires a user before context loading. Public
/// actions skip that filter, then check permissions with a context. This
/// includes the HorizonMode public read actions on private courses.
pub async fn anonymous_401(
    ctx: &crate::ctx::Ctx,
    parts: &axum::http::request::Parts,
    res: axum::response::Response,
) -> Result<axum::response::Response, super::Fallback> {
    if res.status() != axum::http::StatusCode::UNAUTHORIZED || ctx.login.is_some() {
        return Ok(res);
    }
    let path = parts.uri.path();
    let method = if parts.method == axum::http::Method::HEAD { "GET" } else { parts.method.as_str() };
    let public = matches!(crate::route_actions::find(method, path), Some(
        ("assignments_api" | "context_modules_api" | "wiki_pages_api", "index" | "show")
        | ("courses", "api_settings" | "permissions" | "locks")
        | ("assignment_groups", "index")
        | ("files", "api_index" | "api_show" | "public_url" | "images")
        | ("folders", "api_index" | "show" | "resolve_path")
        | ("content_exports_api", "index" | "show" | "create")
    ));
    let (course, account) = if public {
        // Resolve non-numeric ids through the same api_find as get_context.
        let raw = path.strip_prefix("/api/v1/").unwrap_or(path);
        let resolved;
        let path = if crate::page::locale::context_not_by_id(path)
            && let Some((kind, rest)) = raw.split_once('/')
            && let Some((id, _)) = rest.split_once('/')
        {
            let id = match kind {
                "courses" => super::find::course_id_in(ctx, id).await?,
                "accounts" => super::find::account_id(ctx, id).await?,
                "groups" => super::find::group_id(ctx, id).await?,
                _ => None,
            };
            resolved = id.map(|id| format!("/{kind}/{id}")).unwrap_or_default();
            &resolved
        } else {
            path
        };
        crate::page::locale::context_rows(ctx, path).await?
    } else {
        (None, None)
    };
    let context = match (&course, account) {
        (Some((locale, id)), _) => Context::Course(locale.as_deref(), *id),
        (None, Some(id)) => Context::Account(id),
        _ => Context::None,
    };
    let locale = infer(ctx, context).await?;
    localized(res, Some(&locale)).await
}

/// The course's locale when it wins `infer_locale` ([`course_locale_wins`])
/// for the request's `:course_id`, with a user logged in.
pub async fn course_locale_for(call: &super::Call, raw_course: &str) -> Result<Option<String>, super::Fallback> {
    if call.ctx.login.is_none() {
        return Ok(None);
    }
    let raw = raw_course.strip_suffix(".json").unwrap_or(raw_course);
    let Some(id) = super::find::course_id(call, raw).await? else {
        return Ok(None);
    };
    let locale = canvas_db::api_find::course_locale(call.ctx.app.db.default_pool(), id).await?;
    let locale = locale.filter(|l| course_locale_wins(Some(l)));
    if locale.is_some() {
        crumb_pass(call).await?;
    }
    Ok(locale)
}

/// Keep the structured error until the action has selected its locale.
/// A controller may add headers, cookies or fields after authorization.
/// Its own messages and non-JSON bodies must pass through unchanged.
#[derive(Clone)]
pub struct Refusal {
    body: serde_json::Value,
    encoding: super::Encoding,
    key: &'static str,
}

impl Refusal {
    pub fn from_json(
        status: axum::http::StatusCode,
        body: &serde_json::Value,
        encoding: super::Encoding,
    ) -> Option<Self> {
        use axum::http::StatusCode;
        if !matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            return None;
        }
        let key = match body["errors"][0]["message"].as_str()? {
            "user not authorized to perform that action" => "lib.auth.not_authorized",
            "user authorization required" => "lib.auth.authentication_required",
            _ => return None,
        };
        Some(Self { body: body.clone(), encoding, key })
    }
}

/// Translate only Rails' standard `render_json_unauthorized` messages.
/// This needs no fallible read of the response stream after action writes.
pub async fn localized(
    mut res: axum::response::Response, locale: Option<&str>,
) -> Result<axum::response::Response, super::Fallback> {
    if let Some(locale) = locale.filter(|l| *l != "en")
        && let Some(mut refusal) = res.extensions_mut().remove::<Refusal>()
    {
        let message = &mut refusal.body["errors"][0]["message"];
        *message = crate::i18n::t(locale, refusal.key, message.as_str().unwrap_or_default(), &[]).into();
        res.headers_mut().remove(axum::http::header::CONTENT_LENGTH);
        *res.body_mut() = axum::body::Body::from(refusal.encoding.encode(refusal.body));
    }
    Ok(res)
}

/// `Canvas::ICU.choose_pg12_collation` for a locale from [`AVAILABLE`]:
/// `<locale without -x-…>-u-kn-true` where ICU tailors the language's
/// collation, else the root `und-u-kn-true` (captured from
/// `Canvas::ICU.collator.rules.empty?` per available locale).
pub fn collation(locale: &str) -> &'static str {
    const TAILORED: &[(&str, &str)] = &[
        ("ar", "ar-u-kn-true"), ("cy", "cy-u-kn-true"), ("da", "da-u-kn-true"), ("da-x-k12", "da-u-kn-true"),
        ("el", "el-u-kn-true"), ("es", "es-u-kn-true"), ("es-ES", "es-ES-u-kn-true"), ("fa", "fa-u-kn-true"),
        ("fi", "fi-u-kn-true"), ("fr-CA", "fr-CA-u-kn-true"), ("he", "he-u-kn-true"), ("hi", "hi-u-kn-true"),
        ("hu", "hu-u-kn-true"), ("hy", "hy-u-kn-true"), ("is", "is-u-kn-true"), ("ja", "ja-u-kn-true"),
        ("ko", "ko-u-kn-true"), ("nb", "nb-u-kn-true"), ("nb-x-k12", "nb-u-kn-true"), ("nn", "nn-u-kn-true"),
        ("pl", "pl-u-kn-true"), ("ru", "ru-u-kn-true"), ("sl", "sl-u-kn-true"), ("sv", "sv-u-kn-true"),
        ("sv-x-k12", "sv-u-kn-true"), ("th", "th-u-kn-true"), ("tr", "tr-u-kn-true"), ("uk", "uk-u-kn-true"),
        ("vi", "vi-u-kn-true"), ("zh-Hans", "zh-Hans-u-kn-true"), ("zh-Hant", "zh-Hant-u-kn-true"),
    ];
    TAILORED.iter().find(|(l, _)| *l == locale).map_or("und-u-kn-true", |(_, c)| c)
}

/// `infer_locale` settled by a source before the browser's: the course's
/// locale, the user's, the session's, the course's account chain default or
/// the root account's default. The browser source (and its
/// `browser_locale` save) never runs then, so an action whose successful
/// JSON has no translated text answers as in English. `false` (keep the
/// English checks) for a masquerade or Student View, where the user source
/// is `not_fake_student_user`.
pub async fn settled_before_browser(
    call: &super::Call,
    course: Option<(Option<&str>, i64)>,
) -> Result<bool, super::Fallback> {
    Ok(settled_locale(call, course).await?.is_some())
}

/// [`settled_before_browser`]'s locale.
pub async fn settled_locale(
    call: &super::Call,
    course: Option<(Option<&str>, i64)>,
) -> Result<Option<String>, super::Fallback> {
    // Without a user the controller's refusal runs before get_context.
    // Defer the translation to anonymous_401, which knows the action.
    if call.ctx.login.is_none() {
        return Ok(None);
    }
    let available = |l: Option<&str>| l.filter(|l| AVAILABLE.contains(l)).map(str::to_string);
    if let Some((locale, _)) = course
        && let Some(l) = available(locale)
    {
        crumb_pass(call).await?;
        return Ok(Some(l));
    }
    let pool = call.ctx.app.db.default_pool();
    if let Some(login) = call.ctx.login.as_ref() {
        if login.real.is_some() {
            return Ok(None);
        }
        let user = canvas_db::users::profile(pool, login.user.id).await?;
        if let Some(l) = available(user.as_ref().and_then(|u| u.locale.as_deref())) {
            return Ok(Some(l));
        }
    }
    if let Some(l) = available(call.ctx.session.as_ref().and_then(|s| s.locale.as_deref())) {
        return Ok(Some(l));
    }
    if let Some((_, account_id)) = course {
        // `Account.recursive_default_locale_for_id`: the nearest available
        // default (`Account#default_locale` is nil for an unavailable one)
        let chain = canvas_db::serializer_rows::accounts_with_chain(pool, &[account_id]).await?;
        let mut id = Some(account_id);
        while let Some(a) = id.and_then(|i| chain.iter().find(|a| a.id == i)) {
            if let Some(l) = available(a.default_locale.as_deref()) {
                crumb_pass(call).await?;
                return Ok(Some(l));
            }
            id = a.parent_account_id;
        }
    }
    let root = canvas_db::serializer_rows::accounts_with_chain(pool, &[call.ctx.domain_root_account.id]).await?;
    Ok(available(root.iter().find(|a| a.id == call.ctx.domain_root_account.id).and_then(|a| a.default_locale.as_deref())))
}
