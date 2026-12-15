//! `ApplicationController#browser_supported?` and `BrowserSupport.supported?`
//! (`lib/browser_support.rb`, the `browser` 6.2 gem's detection, and
//! `config/browsers.yml`'s minimums).

use std::sync::OnceLock;

/// `request.user_agent.to_s.sum`: Ruby's 16-bit byte checksum, which the
/// session keeps as `browser_key`.
pub fn key(user_agent: &str) -> i64 {
    i64::from(user_agent.bytes().fold(0u16, |s, b| s.wrapping_add(u16::from(b))))
}

struct Config {
    /// (browser, minimum version) from `minimums`.
    minimums: Vec<(String, String)>,
    /// `chrome_os_lts`: (chrome version, platform version).
    lts: (String, String),
}

fn config() -> &'static Config {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let root = std::path::PathBuf::from(std::env::var("CANVAS_ROOT").unwrap_or_else(|_| ".".into()));
        let yml = std::fs::read_to_string(root.join("config/browsers.yml")).unwrap_or_default();
        let doc = yaml_rust2::YamlLoader::load_from_str(&yml).ok().and_then(|d| d.into_iter().next());
        let text = |y: &yaml_rust2::Yaml| match y {
            yaml_rust2::Yaml::Integer(i) => Some(i.to_string()),
            yaml_rust2::Yaml::Real(r) | yaml_rust2::Yaml::String(r) => Some(r.clone()),
            _ => None,
        };
        let minimums = doc
            .as_ref()
            .and_then(|d| d["minimums"].as_hash().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|(k, v)| Some((k.as_str()?.to_string(), text(v)?)))
            .collect();
        let lts = doc
            .as_ref()
            .map(|d| {
                let l = &d["chrome_os_lts"];
                (text(&l["chrome"]).unwrap_or_default(), text(&l["platform"]).unwrap_or_default())
            })
            .unwrap_or_default();
        Config { minimums, lts }
    })
}

/// `BrowserSupport.supported?(user_agent)`.
pub fn supported(ua: &str) -> bool {
    let b = Browser::detect(ua);
    let platform = platform(ua);
    // `respondus?`
    if (platform == Platform::Mac && regex_like_respondus(ua, " CMAC "))
        || (platform == Platform::Windows && regex_like_respondus(ua, " CLDB "))
    {
        return true;
    }
    let c = config();
    // `chrome_os_lts?`
    if platform == Platform::ChromeOs
        && b.is(Kind::Chrome, &format!("= {}", c.lts.0))
        && cros_platform(ua).is_some_and(|p| p.starts_with(&c.lts.1))
    {
        return true;
    }
    !c.minimums.iter().any(|(name, version)| {
        let kind = match name.as_str() {
            "chrome" => Kind::Chrome,
            "safari" => Kind::Safari,
            "firefox" => Kind::Firefox,
            "edge" => Kind::Edge,
            "opera" => Kind::Opera,
            "ie" => Kind::Ie,
            _ => return false,
        };
        b.is(kind, &format!("< {version}"))
    })
}

/// `/ CMAC \d[.\d]+;/` and `/ CLDB \d[.\d]+;/`.
fn regex_like_respondus(ua: &str, tag: &str) -> bool {
    ua.match_indices(tag).any(|(i, _)| {
        let rest = &ua[i + tag.len()..];
        let mut chars = rest.chars();
        if !chars.next().is_some_and(|c| c.is_ascii_digit()) {
            return false;
        }
        let tail: String = chars.take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        !tail.is_empty() && rest[1 + tail.len()..].starts_with(';')
    })
}

/// What follows `X11; CrOS \w+ ` (`/X11; CrOS \w+ #{lts.platform}/` matches
/// when it starts with the LTS platform).
fn cros_platform(ua: &str) -> Option<String> {
    let i = ua.find("X11; CrOS ")?;
    let rest = &ua[i + "X11; CrOS ".len()..];
    let arch_end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    if arch_end == 0 || !rest[arch_end..].starts_with(' ') {
        return None;
    }
    Some(rest[arch_end + 1..].to_string())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Chrome,
    Safari,
    Firefox,
    Edge,
    Opera,
    Ie,
    Other,
}

struct Browser<'a> {
    kind: Kind,
    ua: &'a str,
}

impl<'a> Browser<'a> {
    /// `Browser.new(ua)`: the first of the gem's matchers, in order.
    fn detect(ua: &'a str) -> Browser<'a> {
        let has = |s: &str| ua.contains(s);
        let lower = ua.to_ascii_lowercase();
        let has_i = |s: &str| lower.contains(s);
        let kind = if has("S40OviBrowser") || has("UCBrowser") || has("PhantomJS") || has("BlackBerry") || has("BB10") {
            Kind::Other
        } else if has("Opera") || has("OPR/") {
            Kind::Opera
        } else if edge(ua) {
            Kind::Edge
        } else if (has("MSIE") && !has("Opera")) || modern_ie(ua) {
            Kind::Ie
        } else if has("Firefox") || has("FxiOS") {
            Kind::Firefox
        } else if has("Otter")
            || has("Epiphany")
            || has("FBAV")
            || has("FBAN")
            || has("Instagram")
            || has("Snapchat")
            || has_i("__weibo__")
            || has_i("micromessenger")
            || has("QQ/")
            || has_i("qq/")
            || has_i("qqbrowser")
            || has_i("alipayclient")
            || has("Electron")
            || has("YaBrowser")
            || has("SputnikBrowser")
            || has("DuckDuckGo")
            || has("SamsungBrowser")
            || has_i("huaweibrowser")
            || has("MiuiBrowser")
            || has_i("maxthon")
            || has_i("sogoumobilebrowser")
            || word_se(ua)
            || has("GSA")
        {
            Kind::Other
        } else if (has("Chrome") || has("CriOS")) && !(has("PhantomJS") || has("FxiOS") || has("ArchiveBot")) {
            Kind::Chrome
        } else if has("Safari") && platform(ua) != Platform::Linux && !(has("PhantomJS") || has("FxiOS")) {
            Kind::Safari
        } else {
            Kind::Other
        };
        Browser { kind, ua }
    }

    fn full_version(&self) -> Option<String> {
        let ua = self.ua;
        let after = |tag: &str| -> Option<String> {
            let i = ua.find(tag)?;
            let v: String = ua[i + tag.len()..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            (!v.is_empty()).then_some(v)
        };
        match self.kind {
            Kind::Chrome => Some(
                after("Chrome/")
                    .or_else(|| after("CriOS/"))
                    .or_else(|| after("Safari/"))
                    .or_else(|| after("AppleWebKit/"))
                    .unwrap_or_else(|| "0.0".into()),
            ),
            Kind::Safari => Some(
                after("Version/")
                    .or_else(|| after("Safari/"))
                    .or_else(|| after("AppleWebKit/"))
                    .unwrap_or_else(|| "0.0".into()),
            ),
            Kind::Firefox => Some(
                // `(?:Firefox|FxiOS)/`: the leftmost of the two
                match (ua.find("Firefox/"), ua.find("FxiOS/")) {
                    (Some(a), Some(b)) if b < a => after("FxiOS/"),
                    (Some(_), _) => after("Firefox/"),
                    (None, Some(_)) => after("FxiOS/"),
                    (None, None) => None,
                }
                .unwrap_or_else(|| "0.0".into()),
            ),
            // the minimums only name chrome, safari and firefox today
            _ => None,
        }
    }

    /// `browser.<kind>?(requirement)`: `detect_version?` with
    /// `Gem::Requirement`; a version Gem can't parse is false.
    fn is(&self, kind: Kind, requirement: &str) -> bool {
        if self.kind != kind {
            return false;
        }
        let Some(actual) = self.full_version().and_then(|v| gem_version(&v)) else {
            return false;
        };
        let (op, want) = requirement.split_once(' ').unwrap_or(("=", requirement));
        let Some(want) = gem_version(want) else { return false };
        let ord = compare(&actual, &want);
        match op {
            "<" => ord.is_lt(),
            "<=" => ord.is_le(),
            ">" => ord.is_gt(),
            ">=" => ord.is_ge(),
            "=" => ord.is_eq(),
            "!=" => ord.is_ne(),
            _ => false,
        }
    }
}

/// `Gem::Version.create` for the gem's `[\d.]+` captures: dot-separated
/// numbers, else nothing (Ruby raises, and the gem answers false).
fn gem_version(v: &str) -> Option<Vec<u64>> {
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    v.split('.').map(|p| p.parse().ok()).collect()
}

/// `Gem::Version#<=>`: segment by segment, trailing zeros ignored.
fn compare(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
    let n = a.len().max(b.len());
    (0..n).map(|i| a.get(i).unwrap_or(&0).cmp(b.get(i).unwrap_or(&0))).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal)
}

/// `%r{((?:Edge|Edg|EdgiOS|EdgA)/[\d.]+|Trident/8)}`.
fn edge(ua: &str) -> bool {
    ["Edge/", "Edg/", "EdgiOS/", "EdgA/"].iter().any(|t| {
        ua.match_indices(t).any(|(i, _)| ua[i + t.len()..].starts_with(|c: char| c.is_ascii_digit() || c == '.'))
    }) || ua.contains("Trident/8")
}

/// `%r{Trident/.*?; rv:(.*?)}`.
fn modern_ie(ua: &str) -> bool {
    ua.find("Trident/").is_some_and(|i| ua[i..].contains("; rv:"))
}

/// `/\bSE\b/`.
fn word_se(ua: &str) -> bool {
    let b = ua.as_bytes();
    ua.match_indices("SE").any(|(i, _)| {
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        (i == 0 || !word(b[i - 1])) && b.get(i + 2).is_none_or(|c| !word(*c))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Platform {
    ChromeOs,
    Mac,
    Windows,
    Linux,
    Other,
}

/// `Browser::Platform#subject`'s first match, in the gem's order.
fn platform(ua: &str) -> Platform {
    let has = |s: &str| ua.contains(s);
    if has("AdobeAIR") {
        Platform::Other
    } else if has("CrOS") {
        Platform::ChromeOs
    } else if has("Windows CE")
        || has("Windows Phone")
        || (has("Android") && !has("KAIOS"))
        || has("BB10")
        || has("BlackBerry")
        || ["iPhone", "iPad", "iPod", "CriOS"].iter().any(|s| has(s))
    {
        Platform::Other
    } else if has("Mac") {
        Platform::Mac
    } else if has("KAIOS")
        || (has("Firefox") && !["Android", "Linux", "BlackBerry", "Windows", "Mac"].iter().any(|s| has(s)))
    {
        Platform::Other
    } else if has("Windows") {
        Platform::Windows
    } else if has("Linux") {
        Platform::Linux
    } else {
        Platform::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_rubys_sum() {
        // "Mozilla/5.0 Chrome/145.0.0.0".sum == 2043 (Ruby)
        assert_eq!(key("Mozilla/5.0 Chrome/145.0.0.0"), 2043);
        assert_eq!(key("Mozilla/5.0 Firefox/80.0"), 1922);
        assert_eq!(key(""), 0);
    }

    #[test]
    fn detects_versions() {
        let chrome = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36";
        assert_eq!(Browser::detect(chrome).kind, Kind::Chrome);
        assert!(!Browser::detect(chrome).is(Kind::Chrome, "< 107"));
        assert!(Browser::detect("Mozilla/5.0 Chrome/90.1").is(Kind::Chrome, "< 107"));
        assert_eq!(Browser::detect("Mozilla/5.0 Firefox/80.0").kind, Kind::Firefox);
        let edge = "Mozilla/5.0 (Windows NT 10.0) AppleWebKit/537.36 Chrome/90.0 Safari/537.36 Edg/90.0";
        assert_eq!(Browser::detect(edge).kind, Kind::Edge);
        let safari = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15) AppleWebKit/605.1.15 Version/13.1 Safari/605.1.15";
        assert!(Browser::detect(safari).is(Kind::Safari, "< 14"));
        // Safari on Linux is not Safari
        assert_eq!(Browser::detect("Mozilla/5.0 (X11; Linux) Safari/605").kind, Kind::Other);
    }
}
