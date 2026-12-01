//! `LocaleSelection#infer_locale` facts for JSON actions whose answer has
//! no translated text.

/// `config/locales/*.yml` (`I18n.available_locales`), plus `en`.
const AVAILABLE: &[&str] = &[
    "ar", "ca", "cy", "da", "da-x-k12", "de", "el", "en", "en-AU", "en-CA", "en-GB", "es", "es-ES", "fa", "fi",
    "fr", "fr-CA", "ga", "he", "hi", "ht", "hu", "hy", "id", "is", "it", "ja", "ko", "mi", "ms", "nb",
    "nb-x-k12", "nl", "nn", "pl", "pt", "pt-BR", "ru", "sl", "sv", "sv-x-k12", "th", "tr", "uk", "vi",
    "zh-Hans", "zh-Hant",
];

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
    if call.ctx.login.is_none() {
        return Ok(false);
    }
    let raw = raw_course.strip_suffix(".json").unwrap_or(raw_course);
    let Some(id) = super::find::course_id(call, raw).await? else {
        return Ok(false);
    };
    let locale = canvas_db::api_find::course_locale(call.ctx.app.db.default_pool(), id).await?;
    Ok(course_locale_wins(locale.as_deref()))
}

/// Only a successful answer is free of translated text: error messages
/// (`render_unauthorized_action`, not found, validation) are translated.
pub fn untranslated(res: axum::response::Response, wins: bool) -> Result<axum::response::Response, super::Fallback> {
    if wins && !res.status().is_success() {
        return Err(super::Fallback("course locale"));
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
    let available = |l: Option<&str>| l.filter(|l| AVAILABLE.contains(l)).map(str::to_string);
    if let Some((locale, _)) = course
        && let Some(l) = available(locale)
    {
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
    if call.ctx.session.as_ref().is_some_and(|s| s.has_locale) {
        return Ok(None);
    }
    if let Some((_, account_id)) = course {
        // `Account.recursive_default_locale_for_id`: the nearest available
        // default (`Account#default_locale` is nil for an unavailable one)
        let chain = canvas_db::serializer_rows::accounts_with_chain(pool, &[account_id]).await?;
        let mut id = Some(account_id);
        while let Some(a) = id.and_then(|i| chain.iter().find(|a| a.id == i)) {
            if let Some(l) = available(a.default_locale.as_deref()) {
                return Ok(Some(l));
            }
            id = a.parent_account_id;
        }
    }
    let root = canvas_db::serializer_rows::accounts_with_chain(pool, &[call.ctx.domain_root_account.id]).await?;
    Ok(available(root.iter().find(|a| a.id == call.ctx.domain_root_account.id).and_then(|a| a.default_locale.as_deref())))
}
