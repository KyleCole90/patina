//! The part of `routes::assignments::pages::tool_page` other areas use; the rest is in
//! rust/crates/web-assignments/src/routes/assignments/pages/tool_page.rs.

use super::{Fallback, Shell};

/// `ApplicationController#set_return_url` for a `quiz_lti?` assignment:
/// the page the referer names, else `None` (the `external_tool_redirect`
/// success url).
pub async fn quiz_return_url(
    shell: &Shell,
    fenv: &canvas_flags::Env<'_>,
    root_target: &canvas_flags::Target,
    course_id: i64,
    referer: Option<&str>,
) -> Result<Option<String>, Fallback> {
    let Some(r) = referer.filter(|r| !r.is_empty()) else {
        return Ok(None);
    };
    let url = |seg: &str| Some(format!("{}/courses/{course_id}{seg}", shell.base_url));
    let quiz_ref = r.contains("assignments/new") || courses_then(r, false, |rest| rest.starts_with("/quizzes")) || courses_any_then(r, "?quiz_lti");
    if quiz_ref {
        if fenv.feature_enabled(root_target, "newquizzes_on_quiz_page").await? {
            return Ok(url("/quizzes"));
        }
    }
    if courses_then(r, true, |rest| rest.starts_with("/gradebook")) {
        return Ok(url("/gradebook"));
    }
    if courses_then(r, true, str::is_empty) {
        return Ok(url(""));
    }
    if courses_then(r, false, |rest| rest.starts_with("/modules")) || courses_any_then(r, "?module_item_id=") {
        return Ok(url("/modules"));
    }
    if r.find("/courses/").is_some_and(|i| r[i + 9..].contains("?quiz_lti")) {
        return Ok(url("/quizzes"));
    }
    if courses_then(r, false, |rest| rest.starts_with("/assignments")) {
        return Ok(url("/assignments"));
    }
    Ok(None)
}

/// `ref =~ %r{courses/\d+<rest>}`: some `courses/` followed by digits whose
/// remainder satisfies `rest` (`i`: case-insensitive).
pub fn courses_then(r: &str, ci: bool, rest: impl Fn(&str) -> bool) -> bool {
    let hay = if ci { r.to_ascii_lowercase() } else { r.to_string() };
    hay.match_indices("courses/").any(|(i, m)| {
        let after = &hay[i + m.len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && rest(&after[digits..])
    })
}

/// `ref =~ %r{courses/.*<needle>}`
pub fn courses_any_then(r: &str, needle: &str) -> bool {
    r.find("courses/").is_some_and(|i| r[i + 8..].contains(needle))
}
