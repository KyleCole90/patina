//! Group 2 notification templates: account notifications, alerts, blueprints,
//! enrollments, new courses, and updated wiki pages (10 templates).

use canvas_jobs::worker::JobError;
use canvas_web_core::notifications as mail;
use canvas_web_core::redirect::html_escape;
use sqlx::FromRow;

use super::ctx::{
    PathKind, RenderCtx, RenderedParts, load_context, readable_role_type, titleize,
};

pub(super) async fn render(
    c: &RenderCtx<'_>,
    slug: &str,
    path: PathKind,
) -> Result<Option<RenderedParts>, JobError> {
    let out = match slug {
        "account_notification" => render_account_notification(c, path).await?,
        "alert" => render_alert(c, path).await?,
        "blueprint_content_added" => render_blueprint_content_added(c, path).await?,
        "blueprint_sync_complete" => render_blueprint_sync_complete(c, path).await?,
        "enrollment_accepted" => render_enrollment_accepted(c, path).await?,
        "enrollment_invitation" => render_enrollment_invitation(c, path).await?,
        "enrollment_notification" => render_enrollment_notification(c, path).await?,
        "enrollment_registration" => render_enrollment_registration(c, path).await?,
        "new_course" => render_new_course(c, path).await?,
        "updated_wiki_page" => render_updated_wiki_page(c, path).await?,
        _ => return Ok(None),
    };
    Ok(Some(out))
}

async fn render_account_notification(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let (subject_txt, message, acct_name): (String, String, String) = sqlx::query_as(
        "SELECT COALESCE(n.subject, ''), COALESCE(n.message, ''), COALESCE(a.name, '')
           FROM account_notifications n JOIN accounts a ON a.id = n.account_id
          WHERE n.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("AccountNotification"))?;
    let link = c.dashboard_url();
    let subject = format!("{subject_txt}: {acct_name}");
    let plain = c.html_to_text(&message);
    let text = format!("\n\n{plain}\n\n{link}\n");
    if path != PathKind::Email {
        return Ok(c.wrap_plain(subject, Some(link), text));
    }
    let footer = format!(
        "<a href=\"{}\">\n    View Announcement on Dashboard\n  </a>",
        html_escape(&link)
    );
    let inner = format!("\n\n\n{}\n", c.html_to_simple_html(&message));
    Ok(c.wrap_email(subject, Some(link), &text, Some(&inner), Some(&footer), false))
}

#[derive(FromRow)]
struct AlertCriterion {
    criterion_type: String,
    threshold: f64,
}

fn fmt_threshold(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

async fn render_alert(c: &RenderCtx<'_>, path: PathKind) -> Result<RenderedParts, JobError> {
    let criteria: Vec<AlertCriterion> = sqlx::query_as(
        "SELECT criterion_type, threshold FROM alert_criteria WHERE alert_id = $1 ORDER BY id",
    )
    .bind(c.asset_id)
    .fetch_all(c.pool)
    .await?;
    let course_id = c.data.i64("course_id").unwrap_or(0);
    let student_name = c.data.string("student_name").unwrap_or_default();
    let target_uid = c.data.i64("user_id");
    let is_self = target_uid == Some(c.user.id);
    let link = format!("{}/courses/{course_id}", c.base_url);
    let subject = format!("Alert: {student_name}");
    if matches!(path, PathKind::Sms | PathKind::Slack) {
        let head = if is_self {
            "An alert has been triggered for you".to_owned()
        } else {
            format!("An alert has been triggered for {student_name}")
        };
        return Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!("{head}\n\nMore info at {link}\n"),
        ));
    }
    let intro = if is_self {
        if criteria.len() == 1 {
            "An alert has been triggered for you because the following condition has been met:"
                .to_owned()
        } else {
            "An alert has been triggered for you because the following conditions have been met:"
                .to_owned()
        }
    } else if criteria.len() == 1 {
        format!(
            "An alert has been triggered for {student_name} because the following condition has been met:"
        )
    } else {
        format!(
            "An alert has been triggered for {student_name} because the following conditions have been met:"
        )
    };
    if path == PathKind::Summary {
        let mut body = format!("\n{intro}\n");
        for cr in &criteria {
            let t = fmt_threshold(cr.threshold);
            let is_one = (cr.threshold - 1.0).abs() < f64::EPSILON;
            let line = match cr.criterion_type.as_str() {
                "Interaction" => {
                    if is_one {
                        "No student/teacher interaction for one day".to_owned()
                    } else {
                        format!("No student/teacher interaction for {t} or more days")
                    }
                }
                "UngradedCount" => {
                    if is_one {
                        "One or more assignments have not been graded".to_owned()
                    } else {
                        format!("{t} or more assignments have not been graded")
                    }
                }
                "UngradedTimespan" => {
                    if is_one {
                        "One or more submissions have been left ungraded for one or more days"
                            .to_owned()
                    } else {
                        format!(
                            "One or more submissions have been left ungraded for {t} or more days"
                        )
                    }
                }
                _ => String::new(),
            };
            body.push_str(&format!("  {line}\n"));
        }
        return Ok(c.wrap_plain(subject, Some(link), body));
    }
    let desc = |cr: &AlertCriterion| {
        let t = fmt_threshold(cr.threshold);
        match cr.criterion_type.as_str() {
            "Interaction" => format!("No student/teacher interaction for {t} days"),
            "UngradedCount" => format!("{t} or more submissions have not been graded"),
            "UngradedTimespan" => format!("A submission has been left ungraded for {t} days"),
            _ => String::new(),
        }
    };
    let mut text = format!("\n{intro}\n");
    let mut html = format!("\n\n\n<p>\n{}\n</p>\n\n", html_escape(&intro));
    for cr in &criteria {
        let d = desc(cr);
        text.push_str(&format!("  {d}\n"));
        html.push_str(&format!("  <p><em style=\"color: #ff0000;\">{}</em></p>\n", html_escape(&d)));
    }
    text.push_str(&format!("\n{link}\n"));
    if path != PathKind::Email {
        return Ok(c.wrap_plain(subject, Some(link), text));
    }
    let footer = format!("<a href=\"{}\">\n    You can view it here\n  </a>", html_escape(&link));
    Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
}

async fn render_blueprint_content_added(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let (ctx_type, ctx_id, child_sub_id, settings_yaml): (String, i64, Option<i64>, Option<String>) =
        sqlx::query_as(
            "SELECT cm.context_type, cm.context_id, cm.child_subscription_id, cm.migration_settings
               FROM content_migrations cm
              WHERE cm.id = $1",
        )
        .bind(c.asset_id)
        .fetch_optional(c.pool)
        .await?
        .ok_or_else(|| JobError::not_found("ContentMigration"))?;
    let mm_id = settings_yaml.as_deref().and_then(|raw| {
        let s = canvas_policy::facts::Settings::parse(Some(raw));
        s.get("master_migration_id").and_then(|y| y.as_i64())
    });
    let comment: Option<String> = if let Some(mid) = mm_id {
        sqlx::query_scalar("SELECT comment FROM master_courses_master_migrations WHERE id = $1")
            .bind(mid)
            .fetch_optional(c.pool)
            .await?
            .flatten()
    } else {
        None
    };
    let ctx = load_context(c.pool, &ctx_type, ctx_id)
        .await?
        .ok_or_else(|| JobError::not_found(&ctx_type))?;
    let cname = c.apply_course_name(&ctx.name);
    let anchor = format!(
        "!/blueprint/blueprint_subscriptions/{}/{}",
        child_sub_id.map(|v| v.to_string()).unwrap_or_default(),
        c.asset_id
    );
    let link = format!("{}#{anchor}", c.context_prefix(&ctx_type, ctx_id));
    let subject = format!("Blueprint Sync: {cname}");
    let comment_str = comment.as_deref().filter(|s| !s.trim().is_empty());
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!("Blueprint course changes synced to {cname}.\n\nMore info at {link}"),
        )),
        PathKind::Summary => {
            let mut body = format!("\n\nBlueprint Sync: Changes synced to {cname}.\n");
            if let Some(com) = comment_str {
                body.push_str(&format!("\n\"{com}\"\n"));
            }
            Ok(c.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let mut text = format!("\n\nBlueprint course changes have been synced to {cname}.\n");
            let mut html = format!(
                "\n\n\n<p>Blueprint course changes have been synced to {}.</p>\n",
                html_escape(&cname)
            );
            if let Some(com) = comment_str {
                text.push_str(&format!("\n\"{com}\"\n"));
                html.push_str(&format!("\n<p>\"{}\"</p>\n", html_escape(com)));
            }
            text.push_str(&format!("\nView changes: {link}\n"));
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!("<a href=\"{}\">\n    View changes\n  </a>", html_escape(&link));
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_blueprint_sync_complete(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let (master_template_id, course_id, course_name, comment): (i64, i64, String, Option<String>) =
        sqlx::query_as(
            "SELECT mm.master_template_id, mt.course_id, COALESCE(co.name, ''), mm.comment
               FROM master_courses_master_migrations mm
               JOIN master_courses_master_templates mt ON mt.id = mm.master_template_id
               JOIN courses co ON co.id = mt.course_id
              WHERE mm.id = $1",
        )
        .bind(c.asset_id)
        .fetch_optional(c.pool)
        .await?
        .ok_or_else(|| JobError::not_found("MasterCourses::MasterMigration"))?;
    let cname = c.apply_course_name(&course_name);
    let anchor = format!("!/blueprint/blueprint_templates/{master_template_id}/{}", c.asset_id);
    let link = format!("{}/courses/{course_id}#{anchor}", c.base_url);
    let subject = format!("Blueprint Sync Finished: {cname}");
    let comment_str = comment.as_deref().filter(|s| !s.trim().is_empty());
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!("Blueprint course changes synced from {cname}.\n\nMore info at {link}\n"),
        )),
        PathKind::Summary => {
            let mut body = format!("\n\nBlueprint Sync: Changes synced from {cname}.\n");
            if let Some(com) = comment_str {
                body.push_str(&format!("\n\"{com}\"\n"));
            }
            Ok(c.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let mut text = format!(
                "\n\nYour blueprint course, {cname}, has synced changes to all associated courses.\n"
            );
            let mut html = format!(
                "\n\n\n<p>Your blueprint course, {}, has synced changes to all associated courses.</p>\n",
                html_escape(&cname)
            );
            if let Some(com) = comment_str {
                text.push_str(&format!("\n\"{com}\"\n"));
                html.push_str(&format!("\n<p>\"{}\"</p>\n", html_escape(com)));
            }
            text.push_str(&format!("\nMore info: {link}\n"));
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!("<a href=\"{}\">\n    More info\n  </a>", html_escape(&link));
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

#[derive(FromRow)]
struct EnrollmentRow {
    course_id: i64,
    course_name: String,
    course_root_account_id: i64,
    root_account_name: String,
    uuid: Option<String>,
    enrollment_type: String,
    role_name: Option<String>,
    user_name: String,
    user_state: String,
    user_email: Option<String>,
    user_cc_code: Option<String>,
    unique_id: Option<String>,
}

async fn load_enrollment(c: &RenderCtx<'_>) -> Result<EnrollmentRow, JobError> {
    sqlx::query_as::<_, EnrollmentRow>(
        "SELECT e.course_id, COALESCE(co.name, '') AS course_name,
                co.root_account_id AS course_root_account_id,
                COALESCE(ra.name, '') AS root_account_name,
                e.uuid, e.type AS enrollment_type, r.name AS role_name,
                COALESCE(u.name, '') AS user_name, u.workflow_state AS user_state,
                (SELECT path FROM communication_channels WHERE user_id = e.user_id AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1) AS user_email,
                (SELECT confirmation_code FROM communication_channels WHERE user_id = e.user_id AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1) AS user_cc_code,
                (SELECT unique_id FROM pseudonyms WHERE user_id = e.user_id AND workflow_state <> 'deleted' ORDER BY position, id LIMIT 1) AS unique_id
           FROM enrollments e
           JOIN courses co ON co.id = e.course_id
           JOIN accounts ra ON ra.id = co.root_account_id
           JOIN users u ON u.id = e.user_id
           LEFT JOIN roles r ON r.id = e.role_id
          WHERE e.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("Enrollment"))
}

fn enrollment_table_html(user_name: &str, email: &str, login: &str) -> String {
    let login_row = if email != login {
        format!(
            "\n      <tr>\n          <td style=\"padding-right: 10px;\">Username:</td>\n          <td style=\"font-weight: bold;\">{}</td>\n      </tr>\n",
            html_escape(login)
        )
    } else {
        String::new()
    };
    format!(
        "<table border=\"0\" style=\"font-size: 14px; color: #444444;\n    font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';\n    border-collapse: collapse;\">\n    <tr>\n        <td style=\"padding-right: 10px;\">Name:</td>\n        <td style=\"font-weight: bold;\">{}</td>\n    </tr>\n    <tr>\n        <td style=\"padding-right: 10px\">Email:</td>\n        <td style=\"font-weight: bold;\">{}</td>\n    </tr>{login_row}\n</table>",
        html_escape(user_name),
        html_escape(email),
    )
}

async fn render_enrollment_accepted(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let e = load_enrollment(c).await?;
    let cname = c.apply_course_name(&e.course_name);
    let role = readable_role_type(e.role_name.as_deref(), &e.enrollment_type);
    let link = format!("{}/courses/{}/users", c.base_url, e.course_id);
    let subject = format!("{} accepted the Course Invitation", e.user_name);
    let line = format!(
        "{} just accepted their invitation to participate in the course, {cname}. Course role: {role}",
        e.user_name
    );
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = c.context_host(Some(e.course_root_account_id)).await;
            Ok(c.wrap_plain(
                "Canvas Alert".into(),
                None,
                format!(
                    "{} accepted their invitation for the course, {cname}.\nCourse role: {role}\nMore info at {host}\n",
                    e.user_name
                ),
            ))
        }
        PathKind::Summary => Ok(c.wrap_plain(subject, Some(link), format!("\n\n{line}\n"))),
        _ => {
            let text = format!("\n\n{line}\n\nSee the list of current enrollments here:\n{link}\n");
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    See the list of current enrollments\n  </a>",
                html_escape(&link)
            );
            let html = format!("\n\n\n<p>\n  {}\n</p>\n", html_escape(&line));
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_enrollment_invitation(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let e = load_enrollment(c).await?;
    let cname = c.apply_course_name(&e.course_name);
    let role = readable_role_type(e.role_name.as_deref(), &e.enrollment_type);
    let link = match e.uuid.as_deref().filter(|s| !s.is_empty()) {
        Some(uuid) => format!("{}/courses/{}?invitation={uuid}", c.base_url, e.course_id),
        None => format!("{}/courses/{}", c.base_url, e.course_id),
    };
    let subject = "Course Invitation".to_owned();
    let email = e.user_email.as_deref().unwrap_or_default();
    let login = e.unique_id.as_deref().unwrap_or("none");
    let user_line = if email != login {
        format!("Username: {login}")
    } else {
        String::new()
    };
    let sentence =
        format!("You've been invited to participate in the course, {cname}. Course role: {role}");
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = c.context_host(Some(e.course_root_account_id)).await;
            Ok(c.wrap_plain(
                "Canvas Alert".into(),
                None,
                format!(
                    "You've been invited to the course, {cname}.\nCourse role: {role}\nName: {}\nEmail: {email}\n{user_line}\n\nMore info at {host}\n",
                    e.user_name
                ),
            ))
        }
        PathKind::Summary => Ok(c.wrap_plain(subject, Some(link), format!("\n\n{sentence}\n"))),
        _ => {
            let text = format!(
                "\n\n{sentence}\n\nName: {}\nEmail: {email}\n{user_line}\n\nVisit the course page here:\n{link}\n",
                e.user_name
            );
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click here to view the course page\n  </a>",
                html_escape(&link)
            );
            let table = enrollment_table_html(&e.user_name, email, login);
            let html = format!(
                "\n\n\n\n<p>\n  {}\n</p>\n\n{table}\n\n<br><br>\n\n<table width=\"100%\" border=\"0\" style=\"text-align:center;\">\n  <tr>\n    <td>\n      <a href=\"{}\" style=\"color: #FFFFFF; background-color: #2B7ABC; padding: 8px 40px; border-radius: 3px; text-decoration: none; font-weight: bold;\">\n        Get Started\n      </a>\n    </td>\n  </tr>\n</table>\n",
                html_escape(&sentence),
                html_escape(&link),
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_enrollment_notification(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let e = load_enrollment(c).await?;
    let cname = c.apply_course_name(&e.course_name);
    let role = readable_role_type(e.role_name.as_deref(), &e.enrollment_type);
    let link = format!("{}/courses/{}", c.base_url, e.course_id);
    let subject = "Course Enrollment".to_owned();
    let email = e.user_email.as_deref().unwrap_or_default();
    let login = e.unique_id.as_deref().unwrap_or("none");
    let user_line = if email != login {
        format!("Username: {login}")
    } else {
        String::new()
    };
    let sentence = format!("You've been enrolled in the course, {cname}. Course role: {role}");
    let host = c.context_host(Some(e.course_root_account_id)).await;
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!(
                "You've been enrolled in the course, {cname}.\nCourse role: {role}\n\nName: {}\nEmail: {email}\n{user_line}\n\nMore info at {host}\n",
                e.user_name
            ),
        )),
        PathKind::Summary => Ok(c.wrap_plain(subject, Some(link), format!("\n\n{sentence}"))),
        _ => {
            let reg_line = if e.user_state != "registered" {
                e.user_cc_code
                    .as_deref()
                    .map(|code| {
                        format!(
                            "Visit {} to complete registration\n",
                            c.reg_confirm_url(code, Some(&host))
                        )
                    })
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let text = format!(
                "\n\n{sentence}\nName: {}\nEmail: {email}\n{user_line}\n\n{reg_line}\nVisit the course page here:\n{link}\n",
                e.user_name
            );
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = if e.user_state != "registered" {
                if let Some(code) = e.user_cc_code.as_deref() {
                    format!(
                        "<a href=\"{}\">\n      Click here to complete registration\n    </a>",
                        html_escape(&c.reg_confirm_url(code, Some(&host)))
                    )
                } else {
                    format!(
                        "<a href=\"{}\">\n      Click here to view the course page\n    </a>",
                        html_escape(&link)
                    )
                }
            } else {
                format!(
                    "<a href=\"{}\">\n      Click here to view the course page\n    </a>",
                    html_escape(&link)
                )
            };
            let table = enrollment_table_html(&e.user_name, email, login);
            let html = format!(
                "\n\n\n\n<p>\n  {}\n</p>\n\n{table}\n\n<br><br>\n\n<table width=\"100%\" border=\"0\" style=\"text-align:center;\">\n  <tr>\n    <td>\n      <a href=\"{}\" style=\"color: #FFFFFF; background-color: #2B7ABC; padding: 8px 40px; border-radius: 3px; text-decoration: none; font-weight: bold;\">\n        Get Started\n      </a>\n    </td>\n  </tr>\n</table>\n",
                html_escape(&sentence),
                html_escape(&link),
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_enrollment_registration(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let e = load_enrollment(c).await?;
    let cname = c.apply_course_name(&e.course_name);
    let role = readable_role_type(e.role_name.as_deref(), &e.enrollment_type);
    let link = match e.uuid.as_deref().filter(|s| !s.is_empty()) {
        Some(uuid) => format!("{}/courses/{}?invitation={uuid}", c.base_url, e.course_id),
        None => format!("{}/courses/{}", c.base_url, e.course_id),
    };
    let subject = "Course Invitation".to_owned();
    let email = e.user_email.as_deref().unwrap_or_default();
    let login = e.unique_id.as_deref().unwrap_or("none");
    let user_line = if email != login {
        format!("Username: {login}")
    } else {
        String::new()
    };
    let sentence = format!(
        "You've been invited to participate in a class at {}.  The class is called {cname}. Course role: {role}",
        e.root_account_name
    );
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = c.context_host(Some(e.course_root_account_id)).await;
            Ok(c.wrap_plain(
                "Canvas Alert".into(),
                None,
                format!(
                    "You've been invited to {cname}.\nCourse role: {role}\n\nName: {}\nEmail: {email}\n{user_line}\n\nMore info at {host}\n",
                    e.user_name
                ),
            ))
        }
        PathKind::Summary => Ok(c.wrap_plain(
            subject,
            Some(link),
            format!(
                "\n\nYou've been invited to participate in a class at {}.  The class is called {cname}. Course role: {role}\n",
                c.host
            ),
        )),
        _ => {
            let text = format!(
                "\n\n{sentence}\n\nName: {}\nEmail: {email}\n{user_line}\n\nYou'll need to register with Canvas before you can participate in the class.  To get started, visit the course page here:\n{link}\n",
                e.user_name
            );
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let table = enrollment_table_html(&e.user_name, email, login);
            let html = format!(
                "\n\n\n<p>\n  {}\n</p>\n\n{table}\n\n<p>You&#39;ll need to register with Canvas before you can participate in the class.</p>\n\n<br><br>\n\n<table width=\"100%\" border=\"0\" style=\"text-align:center;\">\n  <tr>\n    <td>\n      <a href=\"{}\" style=\"color: #FFFFFF; background-color: #2B7ABC; padding: 8px 40px; border-radius: 3px; text-decoration: none; font-weight: bold;\">\n        Get Started\n      </a>\n    </td>\n  </tr>\n</table>\n",
                html_escape(&sentence),
                html_escape(&link),
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, true))
        }
    }
}

async fn render_new_course(c: &RenderCtx<'_>, path: PathKind) -> Result<RenderedParts, JobError> {
    let (course_name, root_id, root_name): (String, i64, String) = sqlx::query_as(
        "SELECT COALESCE(co.name, ''), co.root_account_id, COALESCE(a.name, '')
           FROM courses co JOIN accounts a ON a.id = co.root_account_id
          WHERE co.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("Course"))?;
    let teachers: Vec<(i64, String, Option<String>)> = sqlx::query_as(
        "SELECT DISTINCT u.id, COALESCE(u.name, ''),
                (SELECT path FROM communication_channels WHERE user_id = u.id AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1)
           FROM enrollments e JOIN users u ON u.id = e.user_id
          WHERE e.course_id = $1 AND e.type = 'TeacherEnrollment' AND e.workflow_state IN ('active', 'invited')
          ORDER BY u.id",
    )
    .bind(c.asset_id)
    .fetch_all(c.pool)
    .await?;
    let cname = c.apply_course_name(&course_name);
    let link = format!("{}/courses/{}", c.base_url, c.asset_id);
    let subject = "New Course".to_owned();
    let host = c.context_host(Some(root_id)).await;
    match path {
        PathKind::Sms | PathKind::Slack => {
            let mut body = format!("A new course, {cname}, has been added for the account {root_name}\n");
            if !teachers.is_empty() {
                body.push_str("Teachers:\n");
                for (_, name, email) in &teachers {
                    body.push_str(&format!("  - {name} ({})\n    \n", email.as_deref().unwrap_or("")));
                }
            }
            body.push_str(&format!("\nMore info at {host}"));
            Ok(c.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let mut body = format!("\nA new course, {cname}, has been added for the account {root_name}\n");
            if !teachers.is_empty() {
                body.push_str("Teachers:\n");
                for (tid, name, email) in &teachers {
                    body.push_str(&format!(
                        "  - {name} ({})\n    {}/courses/{}/users/{tid}\n\n",
                        email.as_deref().unwrap_or(""),
                        c.base_url,
                        c.asset_id
                    ));
                }
            }
            Ok(c.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let mut text = format!(
                "\nNew Course for {root_name}\n\nA course, {cname}, has been added for the account {root_name}\n"
            );
            let mut html = format!(
                "\n\n\n<p>New Course for {}</p>\n\n<p>A course, {}, has been added for the account {}</p>\n",
                html_escape(&root_name),
                html_escape(&cname),
                html_escape(&root_name)
            );
            if !teachers.is_empty() {
                text.push_str("Teachers:\n");
                html.push_str("\n  <p>\n    <strong>Teachers:</strong>\n    <ul style=\"padding: 0; list-style: none;\">\n");
                for (tid, name, email) in &teachers {
                    let turl = format!("{}/courses/{}/users/{tid}", c.base_url, c.asset_id);
                    text.push_str(&format!(
                        "  - {name} ({})\n    {turl}\n\n",
                        email.as_deref().unwrap_or("")
                    ));
                    let email_html = email
                        .as_deref()
                        .map(|em| format!("({})", html_escape(em)))
                        .unwrap_or_default();
                    html.push_str(&format!(
                        "        <li>\n          <a href=\"{}\">{}</a>\n          {email_html}\n        </li>\n",
                        html_escape(&turl),
                        html_escape(name),
                    ));
                }
                html.push_str("    </ul>\n  </p>\n");
            }
            text.push_str(&format!("\n{link}\n"));
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click here to view the course\n  </a>",
                html_escape(&link)
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_updated_wiki_page(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let (title, url_slug, body_html, ctx_type, ctx_id, state): (
        String,
        String,
        Option<String>,
        String,
        i64,
        String,
    ) = sqlx::query_as(
        "SELECT COALESCE(wp.title, ''), COALESCE(wp.url, ''), wp.body,
                wp.context_type, wp.context_id, wp.workflow_state
           FROM wiki_pages wp
          WHERE wp.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("WikiPage"))?;
    let ctx = load_context(c.pool, &ctx_type, ctx_id)
        .await?
        .ok_or_else(|| JobError::not_found(&ctx_type))?;
    let cname = if ctx_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let link = format!("{}/pages/{url_slug}", c.context_prefix(&ctx_type, ctx_id));
    let titled = titleize(&title);
    let subject = format!("Updated Page: {titled}, {cname}");
    let body_raw = body_html.as_deref().unwrap_or("");
    let plain = c.html_to_text(body_raw);
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = c.context_host(Some(ctx.root_account_id)).await;
            Ok(c.wrap_plain(
                "Canvas Alert".into(),
                None,
                format!("{cname} just updated {title}\n\nMore info at {host}\n"),
            ))
        }
        PathKind::Summary => Ok(c.wrap_plain(
            subject,
            Some(link),
            format!("\n\n{}\n", mail::truncate_text(&plain, 200)),
        )),
        _ => {
            let available = state == "active";
            let content = if available {
                plain.clone()
            } else {
                "Wiki page content is locked or not yet available".to_owned()
            };
            let text = format!(
                "\n\nThe page {cname} has been updated.\n\n{titled}\n\n  {content}\n\nYou can review it here: {link}\n"
            );
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click here to review it\n  </a>",
                html_escape(&link)
            );
            let html = format!(
                "\n\n\n<p>The page {} has been updated.</p>\n\n<p><strong>{}</strong></p>\n\n  <p>{}</p>\n",
                html_escape(&cname),
                html_escape(&titleize(&c.html_to_text(&title))),
                html_escape(&content)
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}
