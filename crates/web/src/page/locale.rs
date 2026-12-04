//! `LocaleSelection#infer_locale` for a page: the locale its strings,
//! `<html lang>`, `ENV.LOCALES` and the locale scripts use.
//!
//! Rails asks the localizer at the first translation, after `get_context`,
//! so the context is the one the route names (`:course_id`, `:account_id`,
//! `:group_id`, or the `id` of those controllers' own actions).

use canvas_db::page_locale as db;

use super::Req;
use crate::api::Fallback;
use crate::api::locale::{available, with_aliases};

/// The page's locale, the locale of the home crumb, and the
/// `browser_locale` the browser source saves on the way
/// (`user.update_attribute(:browser_locale, ...)`).
///
/// The home crumb (`add_crumb` in `ApplicationController`) is a
/// `before_action` that runs before `get_context`: its `I18n.t` runs the
/// localizer without a context, and that pass makes the save. `get_context`
/// assigns the localizer again, so the page's strings use the context.
pub(crate) struct Inferred {
    pub locale: String,
    pub crumb_locale: String,
    pub save_browser_locale: Option<String>,
}

enum PathContext {
    Course(i64),
    Account(i64),
    Group(i64),
}

/// The context `get_context` finds for the path.
fn path_context(path: &str) -> Option<PathContext> {
    let mut segs = path.trim_start_matches('/').split('/');
    let kind = segs.next()?;
    let id: i64 = segs.next()?.parse().ok()?;
    match kind {
        "courses" => Some(PathContext::Course(id)),
        "accounts" => Some(PathContext::Account(id)),
        "groups" => Some(PathContext::Group(id)),
        _ => None,
    }
}

/// `infer_locale(context:, user: not_fake_student_user, root_account:,
/// session_locale:, accept_language:)`, run twice as Rails runs it. `user`
/// is `(id, locale, browser_locale)`.
pub(crate) async fn infer(
    req: &Req,
    user: Option<(i64, Option<&str>, Option<&str>)>,
    root_default_locale: Option<&str>,
) -> Result<Inferred, Fallback> {
    let (course, account) = context_rows(&req.ctx, &req.path).await?;
    let lang = req.accept_language.as_deref();
    let crumb = sources(&req.ctx, lang, None, None, user, root_default_locale).await?;
    let locale = if course.is_some() || account.is_some() {
        let course = course.as_ref().map(|(l, a)| (l.as_deref(), *a));
        // the crumb's pass saved any browser locale already
        sources(&req.ctx, lang, course, account, user, root_default_locale).await?.0
    } else {
        crumb.0.clone()
    };
    Ok(Inferred { locale, crumb_locale: crumb.0, save_browser_locale: crumb.1 })
}

/// The context `get_context` finds for `path` (a page path, or the same
/// under `/api/v1`): a course's `(locale, account_id)` (a group's course),
/// or an account's id.
pub(crate) async fn context_rows(
    ctx: &crate::ctx::Ctx,
    path: &str,
) -> Result<(Option<(Option<String>, i64)>, Option<i64>), Fallback> {
    let pool = ctx.app.db.default_pool();
    let path = path.strip_prefix("/api/v1").unwrap_or(path);
    Ok(match path_context(path) {
        Some(PathContext::Course(id)) => (db::course(pool, id).await?, None),
        Some(PathContext::Account(id)) => (None, Some(id)),
        Some(PathContext::Group(id)) => match db::group_context(pool, id).await?.as_ref().map(|(t, i)| (t.as_str(), *i)) {
            Some(("Course", c)) => (db::course(pool, c).await?, None),
            Some(("Account", a)) => (None, Some(a)),
            _ => (None, None),
        },
        None => (None, None),
    })
}

/// `path` names a context `get_context` would look up by something other
/// than a local id (`sis_course_id:`, `self`, a global id).
pub(crate) fn context_not_by_id(path: &str) -> bool {
    let path = path.strip_prefix("/api/v1").unwrap_or(path);
    let mut segs = path.trim_start_matches('/').split('/');
    matches!(segs.next(), Some("courses" | "accounts" | "groups"))
        && segs.next().is_some_and(|id| !id.is_empty() && id.parse::<i64>().is_err())
}

/// One pass of `infer_locale`'s sources: the locale, and the
/// `browser_locale` its browser source saves.
pub(crate) async fn sources(
    ctx: &crate::ctx::Ctx,
    accept_language: Option<&str>,
    course: Option<(Option<&str>, i64)>,
    account: Option<i64>,
    user: Option<(i64, Option<&str>, Option<&str>)>,
    root_default_locale: Option<&str>,
) -> Result<(String, Option<String>), Fallback> {
    let pool = ctx.app.db.default_pool();
    let settled = |l: &str| Ok((l.to_string(), None));
    let ok = |l: Option<&str>| l.filter(|l| available(l)).map(str::to_string);
    if let Some(l) = ok(course.and_then(|(l, _)| l)) {
        return settled(&l);
    }
    if let Some(l) = ok(user.and_then(|(_, l, _)| l)) {
        return settled(&l);
    }
    if let Some(l) = ok(ctx.session.as_ref().and_then(|s| s.locale.as_deref())) {
        return settled(&l);
    }
    if let Some(account) = course.map(|(_, a)| a).or(account) {
        // `Account.recursive_default_locale_for_id`: the nearest available default
        for (_, _, l) in db::account_chain(pool, account).await? {
            if let Some(l) = ok(l.as_deref()) {
                return settled(&l);
            }
        }
    }
    if let Some(l) = ok(root_default_locale) {
        return settled(&l);
    }
    if let Some(header) = accept_language
        && let Some(l) = infer_browser_locale(header)?
    {
        let save = user.filter(|(_, _, b)| *b != Some(l)).map(|_| l.to_string());
        return Ok((l.to_string(), save));
    }
    if let Some(l) = ok(user.and_then(|(_, _, b)| b)) {
        return settled(&l);
    }
    settled("en")
}

/// `LocaleSelection#infer_browser_locale` over `locales_with_aliases`.
/// Duplicate ranges fall back: which one `sort_by` puts first isn't stable.
pub(crate) fn infer_browser_locale(header: &str) -> Result<Option<&'static str>, Fallback> {
    let Some(ranges) = parse_accept_language(header) else {
        return Ok(None);
    };
    for (i, (r, _)) in ranges.iter().enumerate() {
        if ranges[..i].iter().any(|(o, _)| o == r) {
            return Err(Fallback("Accept-Language with a repeated range"));
        }
    }
    // the longest ranges first, `*` last
    let mut ranges = ranges;
    ranges.sort_by_key(|(r, _)| if r == "*" { 1 } else { -(r.matches('-').count() as i64) });
    let mut best: Vec<(&'static str, &'static str, f64, usize)> = Vec::new();
    for (name, locale) in with_aliases() {
        let tag = format!("{}-", name.to_ascii_lowercase());
        if let Some((pos, (_, q))) =
            ranges.iter().enumerate().find(|(_, (r, _))| r == "*" || tag.starts_with(&format!("{r}-")))
            && *q != 0.0
        {
            best.push((name, locale, *q, pos));
        }
    }
    best.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.3.cmp(&b.3))
            .then(a.0.matches('-').count().cmp(&b.0.matches('-').count()))
            .then(a.0.cmp(b.0))
    });
    Ok(best.first().map(|(_, locale, _, _)| *locale))
}

/// The header's ranges (downcased, without `;q=`) and qualities, when it
/// matches `ACCEPT_LANGUAGE`; `QUALITY_VALUE` needs a dot (`q=1` is no
/// quality, so the header doesn't match).
fn parse_accept_language(header: &str) -> Option<Vec<(String, f64)>> {
    let mut out = Vec::new();
    let parts: Vec<&str> = header.split(',').collect();
    for (i, part) in parts.iter().enumerate() {
        // `\s*,\s*` between ranges, nothing around the whole header
        let part = match (i, i + 1 == parts.len()) {
            (0, true) => *part,
            (0, false) => part.trim_end(),
            (_, true) => part.trim_start(),
            _ => part.trim(),
        };
        let (range, q) = match part.split_once(";q=") {
            Some((r, q)) => (r, Some(q)),
            None => (part, None),
        };
        let range_ok = range == "*"
            || (!range.is_empty()
                && range.split('-').all(|s| (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic())));
        if !range_ok {
            return None;
        }
        let quality = match q {
            None => 1.0,
            Some(q) => {
                let (int, frac) = q.split_once('.')?;
                if !(int == "0" || int == "1") || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                q.parse::<f64>().ok()?
            }
        };
        out.push((range.to_ascii_lowercase(), quality));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_locales() {
        let b = |h| infer_browser_locale(h).unwrap();
        assert_eq!(b("es-ES,es;q=0.9,en;q=0.8"), Some("es-ES"));
        assert_eq!(b("en"), Some("en"));
        assert_eq!(b("en-US,en;q=0.9"), Some("en"));
        assert_eq!(b("de-DE"), None);
        assert_eq!(b("de"), Some("de"));
        assert_eq!(b("zh-CN"), Some("zh-Hans"));
        assert_eq!(b("en;q=1"), None);
        assert_eq!(b("en, es;q=0.9"), Some("en"));
        assert_eq!(b("*"), Some("ar"));
        assert_eq!(b("fr;q=0.,en"), Some("en"));
        assert_eq!(b(""), None);
    }
}
