//! `LocaleSelection#infer_locale` facts for JSON actions whose answer has
//! no translated text.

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
    use super::Fallback;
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
        if !canvas_db::users::set_browser_locale(pool, u.id, &l, ctx.clock.now_naive()).await? {
            return Err(Fallback("browser_locale save with callbacks"));
        }
    }
    Ok(locale)
}

/// `set_locale` for an action that answers in English only: the crumb's
/// pass (and its `browser_locale` save), then the pass with `context`,
/// which the action's own text uses. Any locale but `en` goes to Rails.
pub async fn english(ctx: &crate::ctx::Ctx, context: Context<'_>) -> Result<(), super::Fallback> {
    let crumb = infer(ctx, Context::None).await?;
    let locale = match context {
        Context::None => crumb,
        _ => infer(ctx, context).await?,
    };
    if locale != "en" {
        return Err(super::Fallback("locale other than English"));
    }
    Ok(())
}

/// `render_json_unauthorized`'s 401 to a logged-out request, in its
/// locale. Whether `get_context` ran before the refusal decides if the
/// path's context counts, so where that context would change the locale
/// the request goes to Rails (nobody is logged in: no write came before).
pub async fn anonymous_401(
    ctx: &crate::ctx::Ctx,
    path: &str,
    res: axum::response::Response,
) -> Result<axum::response::Response, super::Fallback> {
    use crate::page::locale::{context_not_by_id, context_rows};
    if res.status() != axum::http::StatusCode::UNAUTHORIZED || ctx.login.is_some() {
        return Ok(res);
    }
    let crumb = infer(ctx, Context::None).await?;
    let with_context = if context_not_by_id(path) {
        // a context Rust doesn't look up here; English answers as before
        (crumb == "en").then(|| crumb.clone())
    } else {
        match context_rows(ctx, path).await? {
            (Some((l, a)), _) => Some(infer(ctx, Context::Course(l.as_deref(), a)).await?),
            (None, Some(a)) => Some(infer(ctx, Context::Account(a)).await?),
            (None, None) => Some(crumb.clone()),
        }
    };
    if with_context.as_deref() != Some(crumb.as_str()) {
        return Err(super::Fallback("401 under a context with its own locale"));
    }
    localized(res, Some(&crumb)).await
}

/// Only a successful answer is free of translated text: error messages
/// (`render_unauthorized_action`, not found, validation) are translated.
pub fn untranslated(res: axum::response::Response, wins: bool) -> Result<axum::response::Response, super::Fallback> {
    if wins && !res.status().is_success() {
        return Err(super::Fallback("course locale"));
    }
    Ok(res)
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

/// [`untranslated`] that answers the errors whose text it can translate:
/// `render_json_unauthorized`'s 401 and 403 (`lib.auth.*`), and the 404's
/// untranslated `The specified resource does not exist.`. Any other error
/// in a locale other than English goes to Rails.
pub async fn localized(res: axum::response::Response, locale: Option<&str>) -> Result<axum::response::Response, super::Fallback> {
    let Some(locale) = locale.filter(|l| *l != "en") else {
        return Ok(res);
    };
    if res.status().is_success() {
        return Ok(res);
    }
    const MESSAGES: &[(&str, &str)] = &[
        ("lib.auth.not_authorized", "user not authorized to perform that action"),
        ("lib.auth.authentication_required", "user authorization required"),
    ];
    let (mut parts, body) = res.into_parts();
    let bytes = axum::body::to_bytes(body, 1 << 16).await.map_err(|_| super::Fallback("course locale"))?;
    let text = std::str::from_utf8(&bytes).map_err(|_| super::Fallback("course locale"))?;
    let message = |m: &str| format!(r#"[{{"message":"{m}"}}]"#);
    let body = if text.ends_with(&format!(r#""errors":{}}}"#, message("The specified resource does not exist."))) {
        text.to_string()
    } else {
        let (key, english) = MESSAGES
            .iter()
            .find(|(_, english)| text.ends_with(&format!(r#""errors":{}}}"#, message(english))))
            .ok_or(super::Fallback("course locale"))?;
        // `to_json`: ActiveSupport escapes `<`, `>` and `&`
        let translated = serde_json::to_string(&crate::i18n::t(locale, key, english, &[]))
            .map_err(|_| super::Fallback("course locale"))?
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('&', "\\u0026");
        text.replace(&format!(r#""message":"{english}""#), &format!(r#""message":{translated}"#))
    };
    parts.headers.remove(axum::http::header::CONTENT_LENGTH);
    Ok(axum::response::Response::from_parts(parts, axum::body::Body::from(body)))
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
