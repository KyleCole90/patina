//! Group 6 notification templates: appointments and calendar events (9 templates).

use canvas_jobs::worker::JobError;
use canvas_web_core::notifications as mail;
use canvas_web_core::redirect::html_escape;
use chrono::NaiveDateTime;
use sqlx::FromRow;

use super::ctx::{PathKind, RenderCtx, RenderedParts, load_context};

pub(super) async fn render(
    c: &RenderCtx<'_>,
    slug: &str,
    path: PathKind,
) -> Result<Option<RenderedParts>, JobError> {
    let out = match slug {
        "appointment_canceled_by_user" => render_reservation(c, path, ResKind::CanceledByUser).await?,
        "appointment_deleted_for_user" => render_reservation(c, path, ResKind::DeletedForUser).await?,
        "appointment_reserved_by_user" => render_reservation(c, path, ResKind::ReservedByUser).await?,
        "appointment_reserved_for_user" => render_reservation(c, path, ResKind::ReservedForUser).await?,
        "appointment_group_deleted" => render_appt_group(c, path, GroupEvent::Deleted).await?,
        "appointment_group_published" => render_appt_group(c, path, GroupEvent::Published).await?,
        "appointment_group_updated" => render_appt_group(c, path, GroupEvent::Updated).await?,
        "event_date_changed" => render_cal_event(c, path, false).await?,
        "new_event_created" => render_cal_event(c, path, true).await?,
        _ => return Ok(None),
    };
    Ok(Some(out))
}

#[derive(FromRow)]
struct ApptGroupRow {
    id: i64,
    title: Option<String>,
    start_at: Option<NaiveDateTime>,
    end_at: Option<NaiveDateTime>,
    workflow_state: String,
    participants_per_appointment: Option<i32>,
}

async fn appt_group_is_group(c: &RenderCtx<'_>, ag_id: i64) -> Result<bool, JobError> {
    let sub: Option<String> = sqlx::query_scalar(
        "SELECT sub_context_type FROM appointment_group_sub_contexts
          WHERE appointment_group_id = $1 ORDER BY id LIMIT 1",
    )
    .bind(ag_id)
    .fetch_optional(c.pool)
    .await?;
    Ok(sub.as_deref() == Some("GroupCategory"))
}

async fn appt_group_contexts(c: &RenderCtx<'_>, ag_id: i64) -> Result<(String, String, Option<i64>), JobError> {
    let rows: Vec<(String, i64, String, i64)> = sqlx::query_as(
        "SELECT agc.context_type, agc.context_id,
                CASE WHEN agc.context_type = 'Course' THEN COALESCE(co.name, '')
                     WHEN agc.context_type = 'Group' THEN COALESCE(g.name, '')
                     ELSE '' END,
                COALESCE(co.root_account_id, g.root_account_id, 0)
           FROM appointment_group_contexts agc
           LEFT JOIN courses co ON agc.context_type = 'Course' AND co.id = agc.context_id
           LEFT JOIN groups g ON agc.context_type = 'Group' AND g.id = agc.context_id
          WHERE agc.appointment_group_id = $1
          ORDER BY agc.id",
    )
    .bind(ag_id)
    .fetch_all(c.pool)
    .await?;
    let first_name = rows.first().map(|r| r.2.clone()).unwrap_or_default();
    let first_root = rows.first().map(|r| r.3).filter(|&id| id > 0);
    let user_courses: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT course_id FROM enrollments WHERE user_id = $1 AND workflow_state IN ('active', 'invited')",
    )
    .bind(c.user.id)
    .fetch_all(c.pool)
    .await?;
    let for_user: Vec<String> = rows
        .iter()
        .filter(|(ct, cid, _, _)| ct != "Course" || user_courses.contains(cid))
        .map(|(_, _, name, _)| name.clone())
        .collect();
    let user_joined = if for_user.is_empty() {
        rows.iter().map(|r| r.2.clone()).collect::<Vec<_>>().join(", ")
    } else {
        for_user.join(", ")
    };
    Ok((first_name, user_joined, first_root))
}

async fn appt_group_available_slots(c: &RenderCtx<'_>, ag_id: i64, cap: Option<i32>) -> Result<Option<i64>, JobError> {
    let Some(cap) = cap.filter(|&v| v > 0) else {
        return Ok(None);
    };
    let slots: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT ce.id,
                (SELECT count(*) FROM calendar_events child
                  WHERE child.parent_calendar_event_id = ce.id AND child.workflow_state <> 'deleted')
           FROM calendar_events ce
          WHERE ce.context_type = 'AppointmentGroup' AND ce.context_id = $1
            AND ce.parent_calendar_event_id IS NULL
            AND ce.workflow_state <> 'deleted' AND (ce.start_at IS NULL OR ce.start_at >= $2)",
    )
    .bind(ag_id)
    .bind(c.now)
    .fetch_all(c.pool)
    .await?;
    let max_per = i64::from(cap);
    let avail: i64 = slots.iter().map(|(_, taken)| (max_per - taken).max(0)).sum();
    Ok(Some(avail))
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum ResKind {
    CanceledByUser,
    DeletedForUser,
    ReservedByUser,
    ReservedForUser,
}

async fn render_reservation(
    c: &RenderCtx<'_>,
    path: PathKind,
    kind: ResKind,
) -> Result<RenderedParts, JobError> {
    let (ev_id, title, start_at, end_at, ctx_type, ctx_id, ag_id): (
        i64,
        Option<String>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
        String,
        i64,
        Option<i64>,
    ) = sqlx::query_as(
        "SELECT ce.id, ce.title, ce.start_at, ce.end_at, ce.context_type, ce.context_id,
                CASE WHEN pe.context_type = 'AppointmentGroup' THEN pe.context_id
                     WHEN ce.context_type = 'AppointmentGroup' THEN ce.context_id
                     ELSE NULL END
           FROM calendar_events ce
           LEFT JOIN calendar_events pe ON pe.id = ce.parent_calendar_event_id
          WHERE ce.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("CalendarEvent"))?;
    let ag_id = ag_id.ok_or_else(|| JobError::not_found("AppointmentGroup"))?;
    let ag = sqlx::query_as::<_, ApptGroupRow>(
        "SELECT id, title, start_at, end_at, workflow_state, participants_per_appointment
           FROM appointment_groups WHERE id = $1",
    )
    .bind(ag_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("AppointmentGroup"))?;
    let ctx = load_context(c.pool, &ctx_type, ctx_id).await?;
    let attendee = ctx.as_ref().map(|x| x.name.as_str()).unwrap_or("");
    let (first_course, user_courses, first_root) = appt_group_contexts(c, ag_id).await?;
    let is_group = appt_group_is_group(c, ag_id).await?;
    let body_courses = if is_group {
        first_course.as_str()
    } else {
        user_courses.as_str()
    };
    let group_attendees = if is_group {
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT COALESCE(u.name, '') FROM group_memberships gm JOIN users u ON u.id = gm.user_id
              WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' ORDER BY u.id",
        )
        .bind(ctx_id)
        .fetch_all(c.pool)
        .await?;
        Some(mail::to_sentence(&names))
    } else {
        None
    };
    let updating_user = c.data.updating_user_name(c.pool).await;
    let cancel_reason = c.data.str("cancel_reason");
    let available_slots = appt_group_available_slots(c, ag_id, ag.participants_per_appointment).await?;
    let title_str = title
        .as_deref()
        .or(ag.title.as_deref())
        .unwrap_or("");
    let msg = mail::ReservationMsg {
        ag_id,
        title: title_str,
        start_at,
        attendee,
        group_attendees: group_attendees.as_deref(),
        subject_courses: &user_courses,
        body_courses,
        available_slots,
        updating_user: &updating_user,
        cancel_reason,
    };
    let host = c.context_host(first_root).await;
    if matches!(path, PathKind::Sms | PathKind::Slack) {
        let line = match kind {
            ResKind::CanceledByUser => {
                format!("{updating_user} canceled his/her reservation for \"{title_str}\".")
            }
            ResKind::DeletedForUser => {
                format!("Your time slot for \"{title_str} was canceled\".")
            }
            ResKind::ReservedByUser => {
                format!("{updating_user} has signed up for \"{title_str}\".")
            }
            ResKind::ReservedForUser => {
                format!("You have been signed up for \"{title_str}\".")
            }
        };
        return Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!("{line}\n\nMore info at {host}\n"),
        ));
    }
    if path == PathKind::Summary && kind == ResKind::ReservedForUser {
        let link = format!("{}/appointment_groups/{ag_id}?event_id={ev_id}", c.base_url);
        let subj = format!("You have been signed up for \"{title_str}\" ({body_courses})");
        let when = c.appointment_datetime(start_at, end_at);
        return Ok(c.wrap_plain(
            subj,
            Some(link),
            format!("\n\n{updating_user} has signed you up for \"{title_str}\" ({when}).\n"),
        ));
    }
    let can_read = true;
    let rendered = canvas_serializers::locked_for::in_zone(
        canvas_web_core::time_parse::to_local(&c.tz),
        || match kind {
            ResKind::CanceledByUser => mail::appointment_canceled_by_user(&c.base_url, &msg, can_read, c.now),
            ResKind::DeletedForUser => {
                mail::appointment_deleted_for_user(&c.base_url, &msg, ag.workflow_state == "active", c.now)
            }
            ResKind::ReservedByUser => {
                mail::appointment_reserved(&c.base_url, &msg, ev_id, true, can_read, c.now)
            }
            ResKind::ReservedForUser => {
                mail::appointment_reserved(&c.base_url, &msg, ev_id, false, can_read, c.now)
            }
        },
    );
    Ok(RenderedParts {
        subject: rendered.subject,
        body: rendered.body,
        html_body: if path == PathKind::Email {
            rendered.html_body
        } else {
            String::new()
        },
        url: rendered.url,
        transmission_errors: None,
    })
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum GroupEvent {
    Deleted,
    Published,
    Updated,
}

async fn render_appt_group(
    c: &RenderCtx<'_>,
    path: PathKind,
    kind: GroupEvent,
) -> Result<RenderedParts, JobError> {
    let ag = sqlx::query_as::<_, ApptGroupRow>(
        "SELECT id, title, start_at, end_at, workflow_state, participants_per_appointment
           FROM appointment_groups WHERE id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("AppointmentGroup"))?;
    let (first_course, user_courses, first_root) = appt_group_contexts(c, ag.id).await?;
    let is_group = appt_group_is_group(c, ag.id).await?;
    let body_courses = if is_group {
        first_course.as_str()
    } else {
        user_courses.as_str()
    };
    let title = ag.title.as_deref().unwrap_or("");
    let host = c.context_host(first_root).await;
    if matches!(path, PathKind::Sms | PathKind::Slack) {
        let line = match kind {
            GroupEvent::Deleted => format!("All appointments for \"{title} have been canceled\"."),
            GroupEvent::Published => format!("Signups are open for \"{title}\"."),
            GroupEvent::Updated => format!("New time slots are available for \"{title}\"."),
        };
        return Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!("{line}\n\nMore info at {host}\n"),
        ));
    }
    if path == PathKind::Summary && kind != GroupEvent::Deleted {
        let link = format!("{}/appointment_groups/{}", c.base_url, ag.id);
        let dates = c.date_range_no_words(ag.start_at, ag.end_at);
        let (subj, body) = match kind {
            GroupEvent::Published => (
                format!("Appointment \"{title}\" is available for signup ({user_courses})"),
                format!("\n\nTime slots for \"{title}\" are now available for signup ({dates}).\n"),
            ),
            GroupEvent::Updated => (
                format!("Appointment \"{title}\" has been updated ({user_courses})"),
                format!("\n\nTime slots have been added to \"{title}\" and are available for signup ({dates}).\n"),
            ),
            GroupEvent::Deleted => unreachable!(),
        };
        return Ok(c.wrap_plain(subj, Some(link), body));
    }
    let group_category: Option<String> = if is_group {
        sqlx::query_scalar(
            "SELECT gc.name FROM appointment_group_sub_contexts sc
               JOIN group_categories gc ON gc.id = sc.sub_context_id
              WHERE sc.appointment_group_id = $1 ORDER BY sc.id LIMIT 1",
        )
        .bind(ag.id)
        .fetch_optional(c.pool)
        .await?
    } else {
        None
    };
    let available_slots = appt_group_available_slots(c, ag.id, ag.participants_per_appointment).await?;
    let m = mail::AppointmentGroupMsg {
        ag_id: ag.id,
        title,
        start_at: ag.start_at,
        end_at: ag.end_at,
        subject_courses: &user_courses,
        body_courses,
        group_category: group_category.as_deref(),
        available_slots,
        from_name: &user_courses,
    };
    let cancel_reason = c.data.str("cancel_reason");
    let rendered = canvas_serializers::locked_for::in_zone(
        canvas_web_core::time_parse::to_local(&c.tz),
        || match kind {
            GroupEvent::Deleted => mail::appointment_group_deleted(&c.base_url, &m, cancel_reason, c.now),
            GroupEvent::Published => mail::appointment_group_published(&c.base_url, &m, c.now),
            GroupEvent::Updated => mail::appointment_group_updated(&c.base_url, &m, c.now),
        },
    );
    Ok(RenderedParts {
        subject: rendered.subject,
        body: rendered.body,
        html_body: if path == PathKind::Email {
            rendered.html_body
        } else {
            String::new()
        },
        url: rendered.url,
        transmission_errors: None,
    })
}

async fn render_cal_event(
    c: &RenderCtx<'_>,
    path: PathKind,
    is_new: bool,
) -> Result<RenderedParts, JobError> {
    let (id, title, start_at, end_at, ctx_type, ctx_id, series_uuid, rrule): (
        i64,
        Option<String>,
        Option<NaiveDateTime>,
        Option<NaiveDateTime>,
        String,
        i64,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT id, title, start_at, end_at, context_type, context_id, series_uuid, rrule
           FROM calendar_events WHERE id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("CalendarEvent"))?;
    let ctx = load_context(c.pool, &ctx_type, ctx_id)
        .await?
        .ok_or_else(|| JobError::not_found(&ctx_type))?;
    let cname = if ctx_type == "Course" {
        c.apply_course_name(&ctx.name)
    } else {
        ctx.name.clone()
    };
    let title = title.as_deref().unwrap_or("");
    let link = format!(
        "{}/calendar_events/{id}",
        c.context_prefix(&ctx_type, ctx_id)
    );
    let when = c.datetime_range(start_at, end_at);
    let subject = if is_new {
        format!("New Event - {title}, {cname}")
    } else {
        format!("Event Date Changed: {title}, {cname}")
    };
    let rrule_line = if is_new && series_uuid.is_some() {
        rrule.as_deref().filter(|s| !s.is_empty())
    } else {
        None
    };
    match path {
        PathKind::Sms | PathKind::Slack => {
            let host = c.context_host(Some(ctx.root_account_id)).await;
            let body = if is_new {
                let mut s = format!("New event for {cname}\n\n{title}\n\n  {when}\n");
                if let Some(rr) = rrule_line {
                    s.push_str(&format!("  {rr}\n"));
                }
                s.push_str(&format!("\nMore info at {host}\n"));
                s
            } else {
                format!("{title}, {cname} changed to\n\n  {when}\n\nMore info at {host}\n")
            };
            Ok(c.wrap_plain("Canvas Alert".into(), None, body))
        }
        PathKind::Summary => {
            let mut body = format!("\n\n  {when}\n");
            if let Some(rr) = rrule_line {
                body.push_str(&format!("  {rr}\n"));
            }
            Ok(c.wrap_plain(subject, Some(link), body))
        }
        _ => {
            let text = if is_new {
                let mut s = format!(
                    "\n\nThere's a new event scheduled for {cname} that you should be aware of:\n\n{title}\n\n  {when}\n"
                );
                if let Some(rr) = rrule_line {
                    s.push_str(&format!("  {rr}\n"));
                }
                s.push_str(&format!("\nYou can see details here:\n{link}\n"));
                s
            } else {
                format!(
                    "\n\nThe event, {title}, for the course, {cname}, has changed times. It's now:\n\n  {when}\n\nYou can see details here:\n{link}\n"
                )
            };
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    You can see details here\n  </a>",
                html_escape(&link)
            );
            let html = if is_new {
                let rr_html = rrule_line
                    .map(|rr| format!("\n    <div>\n      {}\n    </div>\n", html_escape(rr)))
                    .unwrap_or_default();
                format!(
                    "\n\n\n<p>There&#39;s a new event scheduled for {} that you should be aware of:</p>\n\n<p><strong>{}</strong></p>\n\n<p><em>\n    {}\n</em>\n{rr_html}</p>\n\n",
                    html_escape(&cname),
                    html_escape(title),
                    html_escape(&when),
                )
            } else {
                format!(
                    "\n\n\n<p>\nThe event, {}, for the course, {}, has changed times. It&#39;s now:\n</p>\n\n<p><em>\n  {}\n</em></p>\n",
                    html_escape(title),
                    html_escape(&cname),
                    html_escape(&when),
                )
            };
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}
