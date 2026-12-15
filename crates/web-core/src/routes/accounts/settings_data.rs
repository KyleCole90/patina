//! Static locale and time zone option lists matching Rails `available_locales` and `I18nTimeZone`.

pub const CROWDSOURCED_LOCALES: &[&str] = &["el", "fa", "he", "hu", "hy", "ko", "nn", "tr", "uk"];

pub const LOCALES: &[(&str, &str)] = &[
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

/// Rails' I18nTimeZone.all order. Cache names only because the current
/// period (and therefore the offset label) depends on the request clock.
pub fn zone_names() -> &'static [String] {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| serde_json::from_str(include_str!("../../../../web-courses/src/routes/courses/timezones.json")).expect("timezones.json"))
}

/// time_zone_options_for_select puts US zones first, then a separator.
pub fn zone_options() -> impl Iterator<Item = &'static str> {
    const US: &[&str] = &[
        "Hawaii",
        "Alaska",
        "Pacific Time (US & Canada)",
        "Arizona",
        "Mountain Time (US & Canada)",
        "Central Time (US & Canada)",
        "Eastern Time (US & Canada)",
        "Indiana (East)",
    ];
    let others = zone_names().iter().map(String::as_str).filter(|name| !US.contains(name));
    US.iter().copied().chain([""]).chain(others)
}

pub fn timezones(now: chrono::NaiveDateTime) -> serde_json::Value {
    serde_json::Value::Array(zone_names().iter().map(|name| serde_json::json!({
        "name": name,
        "name_with_hour_offset": crate::routes::calendar::tz::zone_label(name, now),
    })).collect())
}
