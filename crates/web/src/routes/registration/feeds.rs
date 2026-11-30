//! `announcements#public_feed`: the Atom feed behind an enrollment's code.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::api::{self, Call, Fallback};

/// `announcements#public_feed` for an `enrollment_<uuid>.atom` code: the
/// course's latest 15 published announcements the enrolled user may see.
pub(super) async fn announcements_feed(State(app): State<AppState>, Path(feed_code): Path<String>, req: Request) -> Response {
    let test_host = req
        .headers()
        .get("x-canvas-test-host")
        .and_then(|v| v.to_str().ok())
        .filter(|_| app.test_mode)
        .map(str::to_string);
    let lang = crate::routes::courses::accept_language(&req);
    api::serve(app, req, move |call| announcements_feed_action(call, feed_code, test_host, lang)).await
}

async fn announcements_feed_action(
    call: Call,
    feed_code: String,
    test_host: Option<String>,
    lang: Option<String>,
) -> Result<Response, Fallback> {
    use canvas_db::public_feeds_rows as fdb;
    use canvas_policy::Policy;
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::{CourseId, UserId};

    let Some(code) = feed_code.strip_suffix(".atom") else {
        return Err(Fallback("announcements feed format"));
    };
    let Some(uuid) = code.strip_prefix("enrollment_").filter(|u| !u.is_empty()) else {
        return Err(Fallback("announcements feed context type"));
    };
    crate::routes::courses::english(&call, lang.as_deref()).await?;
    let pool = call.ctx.app.db.default_pool();
    // `set_time_zone` saw the session's user; times print in that zone
    let root_tz = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id).await?;
    if root_tz.as_ref().and_then(|r| r.default_time_zone.as_deref()).is_some_and(|z| z != "Etc/UTC" && z != "UTC") {
        return Err(Fallback("announcements feed account time zone"));
    }
    if let Some(l) = call.ctx.login.as_ref()
        && canvas_db::auth_rows::find_user(pool, l.user.id).await?.and_then(|u| u.time_zone).is_some()
    {
        return Err(Fallback("announcements feed user time zone"));
    }
    // `get_feed_context`: a missing enrollment or unpublished course renders
    // `shared/unauthorized_feed` with its own message
    let Some(e) = fdb::enrollment_by_uuid(pool, uuid).await? else {
        return Err(Fallback("announcements feed unknown enrollment"));
    };
    if e.course_workflow_state != "available" {
        return Err(Fallback("announcements feed unpublished course"));
    }
    let items = fdb::latest_announcements(pool, e.course_id).await?;
    if items.iter().any(|a| a.is_section_specific == Some(true)) {
        return Err(Fallback("announcements feed section specific"));
    }
    // `visible_for?(@enrollment.user)`
    let me = UserId(e.user_id);
    let facts = load_groups(pool, &GroupScope { users: vec![me], courses: vec![CourseId(e.course_id)], ..Default::default() })
        .await
        .map_err(|_| Fallback("announcements feed policy load"))?;
    let env = crate::routes::graphql::flag_env(&call).await?;
    let mut flags = crate::policy_flags::PolicyFlags::new(&call.ctx.app.flags);
    let now = call.ctx.clock.now_naive();
    let (read, admin) = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let Some(c) = facts.courses.get(&CourseId(e.course_id)) else {
                return (false, false);
            };
            let admin = ["manage", "read_as_admin"].iter().any(|r| p.grants(c, Some(me), r));
            (p.grants(c, Some(me), "read_announcements"), admin)
        })
        .await
        .map_err(|_| Fallback("announcements feed policy flags"))?;

    let host = test_host.unwrap_or_else(|| "localhost".to_string());
    let stamp = |t: chrono::NaiveDateTime| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let link = format!("{}/courses/{}/announcements", call.origin, e.course_id);
    let course_name = e.course_name.clone().ok_or(Fallback("announcements feed course without a name"))?;
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n  <author>\n    <name>canvas-lms</name>\n  </author>\n",
    );
    out.push_str(&format!("  <id>{}</id>\n", xml_text(&link)?));
    out.push_str(&format!("  <link href=\"{}\" rel=\"self\"/>\n", xml_attr(&link)?));
    out.push_str(&format!("  <title>{}</title>\n", xml_text(&format!("{course_name} Announcements Feed"))?));
    out.push_str(&format!("  <updated>{}</updated>\n", stamp(now)));
    for a in &items {
        let visible = a.user_id == Some(e.user_id)
            || (read
                && (admin || (!a.lock_at.is_some_and(|t| now > t) && !a.unlock_at.is_some_and(|t| t > now))));
        if !visible {
            continue;
        }
        let author = if a.author_exists {
            a.author_name.clone().ok_or(Fallback("announcements feed author without a name"))?
        } else {
            "No Author".to_string()
        };
        let id = format!("tag:{host},{}:/discussion_topics/discussion_topic_{}", a.created_at.format("%Y-%m-%d"), a.id);
        let href = format!("http://{host}/courses/{}/discussion_topics/{}", e.course_id, a.id);
        let title = format!("Announcement: {}", a.title.as_deref().unwrap_or(""));
        out.push_str("  <entry>\n    <author>\n");
        out.push_str(&format!("      <name>{}</name>\n    </author>\n", xml_text(&author)?));
        out.push_str(&format!("    <content type=\"html\">{}</content>\n", xml_text(a.message.as_deref().unwrap_or(""))?));
        out.push_str(&format!("    <id>{}</id>\n", xml_text(&id)?));
        out.push_str(&format!("    <link href=\"{}\"/>\n", xml_attr(&href)?));
        out.push_str(&format!("    <published>{}</published>\n", stamp(a.created_at)));
        out.push_str(&format!("    <title>{}</title>\n", xml_text(&title)?));
        out.push_str(&format!("    <updated>{}</updated>\n", stamp(a.updated_at)));
        out.push_str(&format!("    <dc:date>{}</dc:date>\n  </entry>\n", stamp(a.updated_at)));
    }
    out.push_str(&format!("  <dc:date>{}</dc:date>\n</feed>\n", stamp(now)));
    let mut res = out.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/atom+xml; charset=utf-8"));
    Ok(res)
}

/// libxml's text escaping; control characters it writes as references are refused.
fn xml_text(s: &str) -> Result<String, Fallback> {
    if s.chars().any(|c| (c as u32) < 0x20 && c != '\n' && c != '\t') {
        return Err(Fallback("Atom feed control character"));
    }
    Ok(s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"))
}

fn xml_attr(s: &str) -> Result<String, Fallback> {
    Ok(xml_text(s)?.replace('"', "&quot;"))
}
