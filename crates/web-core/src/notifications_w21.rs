//! Wave 21 broadcast notification planners and renderers for wiki pages,
//! web conferences, collaborations, and group memberships.

use canvas_db::notify_store::{self as ns, Notification, Plan, Rendered};
use canvas_db::notify_w21_rows as w21db;
use chrono::NaiveDateTime;

use crate::api::Fallback;
use crate::notifications::{base_url, layout, plan_context};
use crate::inflector::titleize;

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn with_footer(base: &str, body: &str) -> String {
    format!(
        "{body}\n\n\n\n\n\n________________________________________\n\nYou received this email because you are participating in one or more classes using Canvas.  To change or turn off email notifications, visit:\n{base}/profile/communication\n\n"
    )
}

// ============================================================================
// Updated Wiki Page (Course & Group, locks, modules, selective release)
// ============================================================================

pub fn updated_wiki_page_for_ctx(
    base: &str,
    context_type: &str,
    context_id: i64,
    context_name: &str,
    url: &str,
    title: &str,
    body: Option<&str>,
    available_for: bool,
) -> Result<Rendered, Fallback> {
    let seg = if context_type == "Group" { "groups" } else { "courses" };
    let link = format!("{base}/{seg}/{context_id}/pages/{url}");
    let too_deep = |_| Fallback::raised("SystemStackError", "stack level too deep".into());
    let titled = titleize(title);
    let title_plain = canvas_a11y::html_text::calendar_text(title).map_err(too_deep)?;
    let title_html = titleize(&title_plain);
    let content_text = if available_for {
        canvas_a11y::html_text::message_text(body.unwrap_or(""), base).map_err(too_deep)?
    } else {
        "Wiki page content is locked or not yet available".to_string()
    };
    let text_body = format!(
        "\nThe page {context_name} has been updated.\n\n{titled}\n\n  {content_text}\n\nYou can review it here: {link}\n"
    );
    let inner = format!(
        "\n<p>The page {} has been updated.</p>\n\n<p><strong>{}</strong></p>\n\n  <p>{}</p>\n",
        html_escape(context_name),
        html_escape(&title_html),
        html_escape(&content_text),
    );
    let footer = format!(
        "<a href=\"{}\">\n    Click here to review it\n  </a>",
        html_escape(&link)
    );
    Ok(Rendered {
        subject: format!("Updated Page: {titled}, {context_name}"),
        body: with_footer(base, &text_body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(context_name.to_string()),
        reply_to_name: None,
    })
}

// ============================================================================
// Web Conference Recording Ready
// ============================================================================

pub fn web_conference_recording_ready(
    base: &str,
    context_type: &str,
    context_id: i64,
    context_name: &str,
    title: &str,
) -> Rendered {
    let seg = if context_type == "Group" { "groups" } else { "courses" };
    let link = format!("{base}/{seg}/{context_id}/conferences");
    let text_body = format!(
        "\nYour recording of {title} for {context_name} is ready.\n\nYou can see the details here: {link}\n"
    );
    let inner = format!(
        "\n<p>Your recording of {} for {} is ready.</p>\n",
        html_escape(title),
        html_escape(context_name),
    );
    let footer = format!(
        "<a href=\"{}\">\n    Click here to see the details\n  </a>",
        html_escape(&link)
    );
    Rendered {
        subject: format!("Web Conference Recording Ready: {context_name}"),
        body: with_footer(base, &text_body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(context_name.to_string()),
        reply_to_name: None,
    }
}

// ============================================================================
// Collaboration Invitation
// ============================================================================

pub fn collaboration_invitation(
    base: &str,
    context_type: &str,
    context_id: i64,
    context_name: &str,
    collab_id: i64,
    title: &str,
    author_short_name: Option<&str>,
    service_name: &str,
    recipient_gmail: Option<&str>,
) -> Rendered {
    let seg = if context_type == "Group" { "groups" } else { "courses" };
    let link = format!("{base}/{seg}/{context_id}/collaborations/{collab_id}");
    let email = recipient_gmail.unwrap_or("");
    let (text_body, html_p) = if let Some(user) = author_short_name {
        let tb = format!(
            "\n\nYou've been invited to collaborate on a document, {title} for\n{context_name}.  The document was created by {user}\nin {service_name} and you were invited using your email address, {email}.\n\nIf that's the wrong email address for this type of collaboration, you'll need to \nchange your profile settings or register with {service_name}.\n\nYou can see the details here:\n{link}\n\n"
        );
        let hp = format!(
            "\n<p>\n  You've been invited to collaborate on a document, {} for {}.  The document was created by {} in {} and you were invited using your email address, {}.\n</p>\n\n<p>If that's the wrong email address for this type of collaboration, you'll need to change your profile settings or register with {}.</p>\n",
            html_escape(title),
            html_escape(context_name),
            html_escape(user),
            html_escape(service_name),
            html_escape(email),
            html_escape(service_name),
        );
        (tb, hp)
    } else {
        let tb = format!(
            "\nYou've been invited to collaborate on a document, {title} for\n{context_name}.  The document was created in {service_name}\nand you were invited using your email address, {email}.\n\nIf that's the wrong email address for this type of collaboration, you'll need to\nchange your profile settings or register with {service_name}.\n\nYou can see the details here:\n{link}\n\n\n"
        );
        let hp = format!(
            "\n<p>\n  You've been invited to collaborate on a document, {} for {}.  The document was created in {} and you were invited using your email address, {}.\n</p>\n\n<p>If that's the wrong email address for this type of collaboration, you'll need to change your profile settings or register with {}.</p>\n",
            html_escape(title),
            html_escape(context_name),
            html_escape(service_name),
            html_escape(email),
            html_escape(service_name),
        );
        (tb, hp)
    };
    let footer = format!(
        "<a href=\"{}\">\n    You can see the details here\n  </a>",
        html_escape(&link)
    );
    Rendered {
        subject: format!("Collaboration Invitation: {context_name}"),
        body: with_footer(base, &text_body),
        html_body: layout(base, &html_p, Some(&footer)),
        url: Some(link),
        from_name: Some(context_name.to_string()),
        reply_to_name: None,
    }
}

// ============================================================================
// Group Membership Broadcasts
// ============================================================================

#[derive(Clone, Copy, Debug)]
pub enum GroupMembershipNotice {
    NewAccepted,
    NewInvited,
    AcceptedFromRequested,
    #[allow(dead_code)]
    RejectedFromRequested,
    NewStudentOrganized,
}

pub struct GroupMembershipBroadcast {
    kind: GroupMembershipNotice,
    notif: Notification,
    plan: Plan,
    group_id: i64,
    group_name: String,
    context_type: String,
    context_id: i64,
    context_name: String,
    root_account_id: i64,
    member_name: String,
    default_from: String,
}

pub async fn group_context_available(
    pool: &canvas_db::PgPool,
    context_type: &str,
    context_id: i64,
    now: NaiveDateTime,
) -> Result<bool, canvas_db::Error> {
    if context_type == "Course" {
        Ok(ns::course_available(pool, context_id).await? && !ns::course_concluded(pool, context_id, now).await?)
    } else {
        Ok(true)
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn plan_group_membership(
    pool: &canvas_db::PgPool,
    group_id: i64,
    group_name: &str,
    context_type: &str,
    context_id: i64,
    root_account_id: i64,
    is_communities: bool,
    user_id: i64,
    kind: GroupMembershipNotice,
    now: NaiveDateTime,
) -> Result<Option<GroupMembershipBroadcast>, Fallback> {
    let notif_name = match kind {
        GroupMembershipNotice::NewAccepted => "New Context Group Membership",
        GroupMembershipNotice::NewInvited => "New Context Group Membership Invitation",
        GroupMembershipNotice::AcceptedFromRequested => "Group Membership Accepted",
        GroupMembershipNotice::RejectedFromRequested => "Group Membership Rejected",
        GroupMembershipNotice::NewStudentOrganized => "New Student Organized Group",
    };
    if ns::notification_by_name(pool, notif_name).await?.is_none() {
        return Ok(None);
    }
    match kind {
        GroupMembershipNotice::NewAccepted | GroupMembershipNotice::NewInvited => {
            if !group_context_available(pool, context_type, context_id, now).await? {
                return Ok(None);
            }
            if !w21db::group_can_participate(pool, context_type, context_id, root_account_id, is_communities, user_id).await? {
                return Ok(None);
            }
        }
        _ => {}
    }
    let recipients: Vec<i64> = match kind {
        GroupMembershipNotice::NewStudentOrganized => {
            if context_type != "Course" {
                return Ok(None);
            }
            w21db::course_active_admin_ids(pool, context_id).await?
        }
        _ => vec![user_id],
    };
    let Some((notif, plan_res)) = plan_context(pool, notif_name, &recipients, root_account_id, if context_type == "Course" { std::slice::from_ref(&context_id) } else { &[] }).await? else {
        return Ok(None);
    };
    let table = if context_type == "Account" { "accounts" } else { "courses" };
    let context_name = ns::names(pool, table, &[context_id]).await?.pop().unwrap_or_default();
    let member_name = w21db::user_display_name(pool, user_id).await?;
    let default_from = w21db::outgoing_email_default_name(pool).await?;
    Ok(Some(GroupMembershipBroadcast {
        kind,
        notif,
        plan: plan_res,
        group_id,
        group_name: group_name.to_string(),
        context_type: context_type.to_string(),
        context_id,
        context_name,
        root_account_id,
        member_name,
        default_from,
    }))
}

impl GroupMembershipBroadcast {
    pub async fn send(
        self,
        pool: &canvas_db::PgPool,
        ctx: &crate::ctx::Ctx,
        membership_id: i64,
        now: NaiveDateTime,
    ) -> Result<(), Fallback> {
        let base = base_url(ctx);
        let seg = if self.context_type == "Account" { "accounts" } else { "courses" };
        let group_link = format!("{base}/{seg}/{}/groups/{}", self.context_id, self.group_id);
        let groups_link = format!("{base}/{seg}/{}/groups", self.context_id);
        let from_name = if self.context_type == "Account" {
            self.default_from.clone()
        } else {
            self.context_name.clone()
        };
        let summary;
        let r = {
            match self.kind {
                GroupMembershipNotice::NewAccepted => {
                    let sentence = if self.context_type == "Account" {
                        format!(
                            "You've been added to a new group for the account {}.  The name of the group is {}.",
                            self.context_name, self.group_name
                        )
                    } else {
                        format!(
                            "You've been added to a new group for the course {}.  The name of the group is {}.",
                            self.context_name, self.group_name
                        )
                    };
                    summary = format!("\n{sentence}\n");
                    let tb = format!(
                        "\nNew Group Membership: {}\n\n{sentence}\n\nYou can check out the group by clicking this link: {group_link}\n",
                        self.group_name
                    );
                    let inner = format!(
                        "\n<p>New Group Membership: {}</p>\n\n<p>\n{}\n</p>\n",
                        html_escape(&self.group_name),
                        html_escape(&sentence),
                    );
                    let footer = format!(
                        "<a href=\"{}\">\n    You can check out the group by clicking here\n  </a>",
                        html_escape(&group_link)
                    );
                    Rendered {
                        subject: format!("New Group Membership for {}", self.context_name),
                        body: with_footer(&base, &tb),
                        html_body: layout(&base, &inner, Some(&footer)),
                        url: Some(group_link),
                        from_name: Some(from_name),
                        reply_to_name: None,
                    }
                }
                GroupMembershipNotice::NewInvited => {
                    let sentence = if self.context_type == "Account" {
                        format!(
                            "You've been invited to join the group {} for the account {}.",
                            self.group_name, self.context_name
                        )
                    } else {
                        format!(
                            "You've been invited to join the group {} for the course {}.",
                            self.group_name, self.context_name
                        )
                    };
                    summary = format!("\n{sentence}\n");
                    let tb = format!(
                        "\nNew Group Membership: {}\n\n{sentence}\n\nYou can check out the group by clicking this link: {group_link}.\n",
                        self.group_name
                    );
                    let inner = format!(
                        "\n<p>New Group Membership: {}</p>\n<p>\n{}\n</p>\n",
                        html_escape(&self.group_name),
                        html_escape(&sentence),
                    );
                    let footer = format!(
                        "<a href=\"{}\">\n    You can check out the group by clicking here\n  </a>",
                        html_escape(&group_link)
                    );
                    Rendered {
                        subject: format!("New Group Membership for {}", self.context_name),
                        body: with_footer(&base, &tb),
                        html_body: layout(&base, &inner, Some(&footer)),
                        url: Some(group_link),
                        from_name: Some(from_name),
                        reply_to_name: None,
                    }
                }
                GroupMembershipNotice::AcceptedFromRequested => {
                    let sentence = if self.context_type == "Account" {
                        format!(
                            "Your request to join the group {} for the account {} has been accepted.",
                            self.group_name, self.context_name
                        )
                    } else {
                        format!(
                            "Your request to join the group {} for the course {} has been accepted.",
                            self.group_name, self.context_name
                        )
                    };
                    summary = format!("\n{sentence}\n");
                    let tb = format!(
                        "\nGroup Request Accepted: {}\n{sentence}\n\nYou can check out the group by clicking this link: {group_link}.\n",
                        self.group_name
                    );
                    let inner = format!(
                        "\n<p>Group Request Accepted: {}</p>\n\n<p>\n{}\n</p>\n",
                        html_escape(&self.group_name),
                        html_escape(&sentence),
                    );
                    let footer = format!(
                        "<a href=\"{}\">\n    Click to check out the group\n  </a>",
                        html_escape(&group_link)
                    );
                    Rendered {
                        subject: format!("Group Membership Accepted: {}", self.group_name),
                        body: with_footer(&base, &tb),
                        html_body: layout(&base, &inner, Some(&footer)),
                        url: Some(group_link),
                        from_name: Some(from_name),
                        reply_to_name: None,
                    }
                }
                GroupMembershipNotice::RejectedFromRequested => {
                    let sentence = if self.context_type == "Account" {
                        format!(
                            "Your request to join the group {} for the account {} has been rejected.",
                            self.group_name, self.context_name
                        )
                    } else {
                        format!(
                            "Your request to join the group {} for the course {} has been rejected.",
                            self.group_name, self.context_name
                        )
                    };
                    summary = format!("\n{sentence}\n");
                    let tb = format!(
                        "\nGroup Request Rejected: {}\n{sentence}\n\nYou can check out other groups by clicking this link: {groups_link}\n",
                        self.group_name
                    );
                    let inner = format!(
                        "\n<p>Group Request Rejected: {}</p>\n\n<p>\n{}\n</p>\n",
                        html_escape(&self.group_name),
                        html_escape(&sentence),
                    );
                    let footer = format!(
                        "<a href=\"{}\">\n    Click to view other groups\n  </a>",
                        html_escape(&groups_link)
                    );
                    Rendered {
                        subject: format!("Group Membership Rejected: {}", self.group_name),
                        body: with_footer(&base, &tb),
                        html_body: layout(&base, &inner, Some(&footer)),
                        url: Some(groups_link),
                        from_name: Some(from_name),
                        reply_to_name: None,
                    }
                }
                GroupMembershipNotice::NewStudentOrganized => {
                    let sentence = if self.context_type == "Account" {
                        format!(
                            "A new student organized group named \"{}\" was created for the account {}. The first member is {}.",
                            self.group_name, self.context_name, self.member_name
                        )
                    } else {
                        format!(
                            "A new student organized group named \"{}\" was created for the course {}. The first member is {}.",
                            self.group_name, self.context_name, self.member_name
                        )
                    };
                    summary = format!("\n{sentence}\n");
                    let tb = format!(
                        "\nNew Student Group: {}\n\n{sentence}\n\nYou can see details for this group by clicking this link: {group_link}.\n",
                        self.group_name
                    );
                    let inner = format!(
                        "\n<p>New Student Group: {}</p>\n\n<p>\n{}\n</p>\n",
                        html_escape(&self.group_name),
                        html_escape(&sentence),
                    );
                    let footer = format!(
                        "<a href=\"{}\">\n    Click here to see details for this group\n  </a>",
                        html_escape(&group_link)
                    );
                    Rendered {
                        subject: format!("New Student Group for {}", self.context_name),
                        body: with_footer(&base, &tb),
                        html_body: layout(&base, &inner, Some(&footer)),
                        url: Some(group_link),
                        from_name: Some(from_name),
                        reply_to_name: None,
                    }
                }
            }
        };
        crate::notifications::write_notice(
            pool, &self.notif, &self.plan, ("GroupMembership", membership_id), Some(self.root_account_id),
            &vec![r.clone(); self.plan.deliveries.len()], now, |_| {
                let subject = match self.kind {
                    GroupMembershipNotice::RejectedFromRequested => format!("Group Membership Rejected for {}", self.group_name),
                    _ => r.subject.clone(),
                };
                (subject, r.url.clone(), summary.clone())
            },
        ).await
    }
}
