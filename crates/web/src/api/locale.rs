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
