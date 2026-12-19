//! The out-of-context discussion entries on a course or group roster user
//! page (ContextController#roster_user's `@messages`), each with the blank
//! reply form. ContextController doesn't populate @grouped_entries here.

use canvas_db::{courses_rows::RosterUserRow, undelete_rows as db};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};

use crate::api::{Call, Encoding, Fallback};
use crate::page::{GroupShell, Req, Shell};
use crate::redirect::html_escape as h;
use crate::routes::{courses::roster_user, discussions::DiscPerm};
use crate::user_content;

/// The roster user page's context: `Course` or `Group`, its id, and the
/// courses its policy reads.
pub(crate) struct MsgContext {
    pub kind: &'static str,
    pub id: i64,
    pub courses: Vec<i64>,
}

impl MsgContext {
    fn segment(&self) -> String {
        match self.kind {
            "Course" => format!("courses/{}", self.id),
            _ => format!("groups/{}", self.id),
        }
    }
}

pub(super) async fn recent(
    req: &Req, shell: &Shell, group: &GroupShell, author: &RosterUserRow, hide_avatar: bool,
) -> Result<String, Fallback> {
    let mc = MsgContext {
        kind: "Group",
        id: group.group.id,
        courses: group.parent_course.iter().map(|c| c.id).collect(),
    };
    recent_in(req, shell, &mc, author, hide_avatar).await
}

/// The first ten of the author's entries in the context's active, not fully
/// anonymous topics that the viewer can read, newest first.
pub(crate) async fn recent_in(
    req: &Req, shell: &Shell, mc: &MsgContext, author: &RosterUserRow, hide_avatar: bool,
) -> Result<String, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let author_avatar = if shell.avatars_enabled && !hide_avatar {
        Some(roster_user::avatar_url(req, shell, author).await?)
    } else {
        None
    };
    let call = Call {
        ctx: req.ctx.clone(),
        params: req.params.clone(),
        origin: req.base_url(),
        enc: Encoding::default(),
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(author.id)],
        groups: if mc.kind == "Group" { vec![mc.id] } else { Vec::new() },
        courses: mc.courses.iter().map(|c| CourseId(*c)).collect(),
        ..Default::default()
    };
    let mut output = String::new();
    let mut count = 0;
    let mut offset = 0;
    loop {
        let messages = db::profile_messages(pool, mc.kind, mc.id, author.id, me, offset).await?;
        if messages.is_empty() { break; }
        let coursework = CourseworkScope {
            discussion_topics: messages.iter().map(|m| m.discussion_topic_id).collect(),
            discussion_entries: messages.iter().map(|m| m.id).collect(),
            ..Default::default()
        };
        let mut perm = DiscPerm::load(&call, &scope, &coursework, &Default::default()).await?;
        let visibility = perm.ask(|p| messages.iter().map(|m| {
            let viewer = Some(UserId(me));
            let topic = p.facts.coursework.discussion_topics.get(&m.discussion_topic_id)?;
            let entry = p.facts.coursework.discussion_entries.get(&m.id)?;
            if p.topic_locked_for(topic, viewer, true) || !p.grants(entry, viewer, "read") {
                return None;
            }
            Some(p.topic_visible(topic, viewer))
        }).collect::<Vec<_>>()).await?;
        for (message, visible) in messages.iter().zip(visibility) {
            let Some(visible) = visible else { continue };
            let body = user_content::rewrite_html(&(&call).into(), message.message.as_deref().unwrap_or(""),
                &user_content::Content {
                    ctx_type: mc.kind, ctx_id: mc.id, media_ctx: None, location: None, viewer: Some(me), is_public: false,
                }).await?;
            output.push_str(&entry(req, shell, mc, author, author_avatar.as_deref(), message, visible, &body, &perm.zone)?);
            count += 1;
            if count == 10 { return Ok(output); }
        }
        if messages.len() < 25 { break; }
        offset += messages.len() as i64;
    }
    Ok(output)
}

#[allow(clippy::too_many_arguments)]
fn entry(
    req: &Req, shell: &Shell, mc: &MsgContext, author: &RosterUserRow, author_avatar: Option<&str>,
    message: &db::ProfileMessage, visible: bool, body: &str, zone: &crate::routes::calendar::tz::CalTz,
) -> Result<String, Fallback> {
    let id = message.id;
    let topic = message.discussion_topic_id;
    let seg = mc.segment();
    let course_id = if mc.kind == "Course" { mc.id.to_string() } else { String::new() };
    let state = h(&message.read_state);
    let title = h(message.title.as_deref().unwrap_or_default());
    let link = if visible {
        format!(r#"<a role="button" href="/{seg}/discussion_topics/{topic}" style="font-size: 1.2em; font-weight: bold;">{title}</a>"#)
    } else { format!("<b> {title} </b>") };
    let (avatar, blank_avatar) = if shell.avatars_enabled {
        let (url, name) = match author_avatar {
            None => ("/images/messages/avatar-50.png".to_owned(), ""),
            Some(url) => (url.to_owned(), author.short_name.as_deref().or(author.name.as_deref()).unwrap_or_default()),
        };
        (format!(r#"<a class="fs-exclude avatar " style="background-image: url({})" href="/{seg}/users/{}"><span class="screenreader-only">{}</span></a>"#, h(&url), author.id, h(name)),
         r#"<span class="fs-exclude avatar " style="background-image: url(/images/messages/avatar-50.png);width: 30px;height: 30px"><span class="screenreader-only"></span></span>"#)
    } else { (String::new(), "") };
    let l = shell.locale.as_str();
    let t = |key, default| h(&crate::i18n::t(l, key, default, &[]));
    let side = crate::i18n::direction(l, "left");
    let timestamp = crate::time_parse::oj_time(zone, message.created_at);
    let date = h(&crate::i18n::datetime_string_event(l, zone.utc_to_local(message.created_at), zone.utc_to_local(req.ctx.clock.now_naive())));
    let raw = h(message.message.as_deref().unwrap_or(""));
    let attachment = match (message.attachment_id, &message.uuid) {
        (Some(file), Some(uuid)) => format!(r#"<div class="attachment_data pull-left">{}: <a href="/files/{file}/download?verifier={}" class="attachment_name">{}</a></div>"#,
            t("discussion_topics.entry.attached_file", "Attached File"), h(uuid), h(message.display_name.as_deref().unwrap_or(""))),
        _ => String::new(),
    };
    let edited = message.editor_id.filter(|id| *id != author.id).map(|editor| format!(
        r#"<div style="font-size: 0.8em;">This comment was edited by <a href="/{seg}/users/{editor}">{}</a>.</div>"#,
        h(message.editor_name.as_deref().unwrap_or("")))).unwrap_or_default();
    let parent = message.parent_id.map(|p| p.to_string()).unwrap_or_default();
    let comment = t("discussion_topics.entry.make_side_comment", "Make a Side Comment...");
    let post = t("discussion_topics.sub_entry.post_message", "Post Message");
    let cancel = t("buttons.cancel", "Cancel");
    let author_name = t("discussion_topics.sub_entry.authors_name", "Author's name");
    let delete = h(&crate::page::assets::get()
        .map_err(|why| Fallback::raised("ActionView::Template::Error", why.into()))?
        .tag_path(&req.scheme, "images/delete.png"));
    let token = if req.ctx.csrf.protect {
        format!(r#"<input type="hidden" name="authenticity_token" value="{}" autocomplete="off" />"#, crate::session::masked_csrf_token(&req.ctx.csrf.token))
    } else { String::new() };
    Ok(format!(r##"<div class="discussion_entry communication_message can_be_marked_as_read {state}"  id="entry_{id}" data-mark-read-url="/api/v1/{seg}/discussion_topics/{topic}/entries/{id}/read">
<div class="header clearfix">
<div class="header_title"><span style="font-size: 0.8em; padding-{side}: 20px;">from {link}</span></div>
<div class="teaser_message"></div><div class="post_date time_ago_date" data-timestamp="{timestamp}">{date}</div><div class="clear"></div></div>
<div class="content"><div style="float: {side}; margin: 0 5px 0 -10px;">{avatar}</div>
<div class="course_id" style="display: none;">{course_id}</div><div class="message user_content">{body}</div>
<textarea class="message_html" style="display: none;">{raw}</textarea><div class="link_box">{attachment}<div class="clear"></div></div>
<div class="subcontent" style="">{edited}
<div class="communication_sub_message reply_message lonely_behavior_message" style="display: none;">
<div class="content behavior_content"><a href="#" class="add_entry_link textarea">{comment}</a></div></div>
<div id="" style="display: none;" class="communication_sub_message  blank can_be_marked_as_read read" data-mark-read-url="">
<div class="header"><div class="header_title"><a title="{author_name}" href="/{seg}/users/" class="user_name"></a></div>
<div class="link_box"><a href="/{seg}/discussion_entries/%7B%7B%20id%20%7D%7D" class="delete_entry_link disabled_link"><img alt="Delete" src="{delete}" /></a></div>
<div class="post_date time_ago_date" data-timestamp="">&nbsp;</div><div class="clear"></div></div>
<div class="content"><div style="float: {side}; margin: 0 5px 0 -10px;">{blank_avatar}</div>
<div class="course_id" style="display: none;">{course_id}</div><div class="message user_content" style="display: none;">&nbsp;</div>
<textarea class="message_html" style="display: none;"></textarea>
<form class="add_sub_message_form" action="/{seg}/discussion_entries" accept-charset="UTF-8" method="post"><input name="utf8" type="hidden" value="&#x2713;" autocomplete="off" />{token}
<input value="{topic}" autocomplete="off" type="hidden" name="discussion_entry[discussion_topic_id]" id="discussion_entry_discussion_topic_id" />
<input value="{id}" class="parent_id" autocomplete="off" type="hidden" name="discussion_entry[parent_id]" id="discussion_entry_parent_id" />
<textarea style="height: 200px;" class="rich_text" name="discussion_entry[message]" id="discussion_entry_message"></textarea>
<div class="button-container" style="padding-bottom: 5px;">
<button type="submit" class="btn btn-small submit_button">{post}</button>
<button type="button" class="btn button-secondary cancel_button">{cancel}</button>
</div></form><div class="clear"></div></div><div class="clear"></div></div></div></div>
<div style="display: none;"><a href="/{seg}/discussion_entries/{id}" class="edit_entry_url">&nbsp;</a>
<span class="parent_id">{parent}</span><span class="id">{id}</span></div></div>
<div class="discussion_subtopic entry_list" id="replies_entry_{id}" style="display: none;"></div>"##))
}
