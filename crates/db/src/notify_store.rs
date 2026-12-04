//! The rows `BroadcastPolicy` and `NotificationMessageCreator#create_message`
//! write for an immediate email notification: default notification policies,
//! staged `Message`s in their weekly partition, and each message's
//! `MessageDispatcher::DeliverWorker` job.
//!
//! [`plan`] works out every recipient channel before any write. Anything the
//! writer doesn't model (summaries, overrides, bouncing or push channels,
//! locales, nicknames, the dashboard feed) comes back as `Err(reason)`, so the
//! caller can hand the request to Rails before it writes.

use chrono::{Datelike, Duration, NaiveDateTime};
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct Notification {
    pub id: i64,
    pub name: String,
    pub category: Option<String>,
    pub delay_for: Option<i32>,
}

/// `BroadcastPolicy.notification_finder.by_name(name)`.
pub async fn notification_by_name(pool: &PgPool, name: &str) -> Result<Option<Notification>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, category, delay_for FROM public.notifications WHERE name = $1 ORDER BY id LIMIT 1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

/// One message to send: `user` on email channel `channel_id` at `to`.
#[derive(Clone, Debug)]
pub struct Delivery {
    pub user_id: i64,
    pub channel_id: i64,
    pub to: String,
}

/// What `create_message` will write for one broadcast.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// `(channel_id, frequency)` default policies to create, in order.
    pub policies: Vec<(i64, &'static str)>,
    pub deliveries: Vec<Delivery>,
}

/// `Notification.types_to_show_in_feed`: these build dashboard stream items.
const FEED_TYPES: &[&str] = &[
    "Assignment Created",
    "Checkpoints Created",
    "Assignment Changed",
    "Assignment Due Date Changed",
    "Assignment Due Date Override Changed",
    "Assignment Graded",
    "Assignment Submitted Late",
    "Grade Weight Changed",
    "Group Assignment Submitted Late",
    "Discussion Mention",
    "Show In Feed",
];

/// `Notification#default_frequency` for a user without `default_notifications_disabled`.
pub fn default_frequency(category: &str) -> &'static str {
    match category {
        "All Submissions" | "Announcement Created By You" | "Announcement Reply" | "Calendar" | "Course Content"
        | "Conversation Created" | "Discussion" | "Files" | "Student Appointment Signups" | "TestNever" => "never",
        "Account Notification" | "Added To Conversation" | "Announcement" | "Appointment Availability"
        | "Appointment Signups" | "Appointment Cancelations" | "Conversation Message" | "Grading" | "Invitation"
        | "DiscussionMention" | "Migration" | "Recording Ready" | "Registration" | "ReportedReply"
        | "TestImmediately" => "immediately",
        "Due Date" | "Grading Policies" | "TestWeekly" => "weekly",
        _ => "daily",
    }
}

#[derive(FromRow)]
struct UserRow {
    workflow_state: String,
    locale: Option<String>,
    root_account_ids: Option<Vec<i64>>,
    preferences: Option<String>,
}

#[derive(FromRow)]
struct ChannelRow {
    id: i64,
    path: String,
    path_type: String,
    workflow_state: String,
    bounce_count: i32,
    root_account_ids: Option<Vec<i64>>,
}

/// `NotificationMessageCreator.new(notification, asset, to_list: users).create_message`
/// for the cases this module writes. `users` is the broadcast's `to` list in order.
/// The ids `User.where(id: ids)` loads, in the order Postgres returns them.
pub async fn heap_order(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
    sqlx::query_scalar(&format!("SELECT \"users\".\"id\" FROM \"public\".\"users\" WHERE \"users\".\"id\" IN ({list})"))
        .fetch_all(pool)
        .await
}

pub async fn plan(pool: &PgPool, n: &Notification, users: &[i64]) -> Result<Result<Plan, &'static str>, sqlx::Error> {
    let category = n.category.as_deref().unwrap_or("");
    if matches!(category, "Registration" | "Migration") {
        return Ok(Err("notification: registration or migration"));
    }
    // `build_dashboard_message_for` writes stream items only for feed types
    if FEED_TYPES.contains(&n.name.as_str()) && !matches!(category, "Summaries" | "Alert") {
        return Ok(Err("notification: dashboard feed type"));
    }
    // `DelayedNotification#iterate_to_list`: `User.where(id: slice)` per 100 keys,
    // in whatever order Postgres returns them (no ORDER BY), so ask the same way
    let mut keys: Vec<i64> = Vec::new();
    for &u in users {
        if !keys.contains(&u) {
            keys.push(u);
        }
    }
    let mut ordered: Vec<i64> = Vec::with_capacity(keys.len());
    for slice in keys.chunks(100) {
        ordered.extend(heap_order(pool, slice).await?);
    }
    let mut out = Plan::default();
    for &uid in &ordered {
        let Some(u) = sqlx::query_as::<_, UserRow>(
            "SELECT workflow_state, locale, root_account_ids, preferences FROM public.users WHERE id = $1",
        )
        .bind(uid)
        .fetch_optional(pool)
        .await?
        else {
            continue;
        };
        let suspended: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM public.pseudonyms WHERE user_id = $1 AND workflow_state = 'suspended')",
        )
        .bind(uid)
        .fetch_one(pool)
        .await?;
        if suspended {
            return Ok(Err("notification: suspended recipient"));
        }
        let channels: Vec<ChannelRow> = sqlx::query_as(
            "SELECT id, path, path_type, workflow_state, bounce_count, root_account_ids \
             FROM public.communication_channels WHERE user_id = $1 AND workflow_state <> 'retired' \
             ORDER BY position, id",
        )
        .bind(uid)
        .fetch_all(pool)
        .await?;
        // `add_channel?`: active, not sms
        let active: Vec<&ChannelRow> =
            channels.iter().filter(|c| c.path_type != "sms" && c.workflow_state == "active").collect();
        if active.is_empty() {
            continue;
        }
        if u.locale.is_some() {
            return Ok(Err("notification: recipient locale"));
        }
        if u.preferences.as_deref().is_some_and(|p| p.contains("default_notifications_disabled")) {
            return Ok(Err("notification: default notifications disabled"));
        }
        let nick: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM public.user_preference_values WHERE user_id = $1 AND key = 'course_nicknames')",
        )
        .bind(uid)
        .fetch_one(pool)
        .await?;
        if nick {
            return Ok(Err("notification: course nickname"));
        }
        let overrides: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM public.notification_policy_overrides o \
             JOIN public.communication_channels c ON c.id = o.communication_channel_id WHERE c.user_id = $1)",
        )
        .bind(uid)
        .fetch_one(pool)
        .await?;
        if overrides {
            return Ok(Err("notification: policy overrides"));
        }
        // `user.email_channel`: the first unretired email channel
        let email_channel = channels.iter().find(|c| c.path_type == "email").map(|c| c.id);
        let user_has_policy: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM public.notification_policies p \
             JOIN public.communication_channels c ON c.id = p.communication_channel_id \
             WHERE c.user_id = $1 AND p.notification_id = $2)",
        )
        .bind(uid)
        .bind(n.id)
        .fetch_one(pool)
        .await?;
        let recent: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM public.messages WHERE user_id = $1 AND to_email \
             AND created_at > now() - interval '24 hours'",
        )
        .bind(uid)
        .fetch_one(pool)
        .await?;
        if recent >= 500 {
            return Ok(Err("notification: too many messages"));
        }
        for c in active {
            if c.path_type != "email" {
                return Ok(Err("notification: non-email channel"));
            }
            // `channel.set_root_account_ids(persist_changes: true)`
            if c.root_account_ids != u.root_account_ids {
                return Ok(Err("notification: channel root_account_ids"));
            }
            if c.bounce_count > 0 {
                return Ok(Err("notification: bouncing channel"));
            }
            // `effective_policy_for`
            let existing: Option<String> = sqlx::query_scalar(
                "SELECT frequency FROM public.notification_policies \
                 WHERE communication_channel_id = $1 AND notification_id = $2 ORDER BY id LIMIT 1",
            )
            .bind(c.id)
            .bind(n.id)
            .fetch_optional(pool)
            .await?;
            let freq: Option<&str> = match existing.as_deref() {
                Some("immediately") => Some("immediately"),
                Some("daily") => Some("daily"),
                Some("weekly") => Some("weekly"),
                Some(_) => Some("never"),
                None if Some(c.id) == email_channel && !user_has_policy => {
                    let f = default_frequency(category);
                    out.policies.push((c.id, f));
                    Some(f)
                }
                None => None,
            };
            if u.workflow_state == "pre_registered" {
                // not immediate: `build_delayed_message_for` summarizes daily/weekly
                if matches!(freq, Some("daily" | "weekly")) {
                    return Ok(Err("notification: summary message"));
                }
                continue;
            }
            match freq {
                Some("immediately") => out.deliveries.push(Delivery { user_id: uid, channel_id: c.id, to: c.path.clone() }),
                Some("daily" | "weekly") => return Ok(Err("notification: summary message")),
                _ => {}
            }
        }
    }
    Ok(Ok(out))
}

/// The rendered parts of one message (`Message#parse!` and `infer_defaults`).
#[derive(Clone, Debug)]
pub struct Rendered {
    pub subject: String,
    pub body: String,
    pub html_body: String,
    pub url: Option<String>,
    pub from_name: Option<String>,
    /// `Messages::NameHelper#reply_to_name` (for user-sourced notifications).
    pub reply_to_name: Option<String>,
}

/// Writes `plan`: the default policies, then each delivery's staged message
/// (`messages_<cwyear>_<cweek>`) and its `DeliverWorker` job. `render` gives each
/// delivery's message. Returns the message ids.
#[allow(clippy::too_many_arguments)]
pub async fn write(
    pool: &PgPool,
    n: &Notification,
    plan: &Plan,
    context_type: &str,
    context_id: i64,
    root_account_id: Option<i64>,
    rendered: &[Rendered],
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    for (cc, freq) in &plan.policies {
        sqlx::query(
            "INSERT INTO public.notification_policies (notification_id, communication_channel_id, frequency, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $4)",
        )
        .bind(n.id)
        .bind(cc)
        .bind(freq)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    let iso = now.date().iso_week();
    let table = format!("messages_{}_{:02}", iso.year(), iso.week());
    let dispatch_at = n.delay_for.map(|d| now + Duration::seconds(d as i64)).unwrap_or(now);
    let mut ids = Vec::new();
    for (d, r) in plan.deliveries.iter().zip(rendered) {
        let id: i64 = sqlx::query_scalar(&format!(
            "INSERT INTO public.{table} (id, \"to\", subject, delay_for, dispatch_at, workflow_state, notification_id, \
               communication_channel_id, context_id, context_type, user_id, created_at, updated_at, notification_name, \
               url, path_type, from_name, to_email, root_account_id, body, html_body, reply_to_name) \
             VALUES (nextval('public.messages_id_seq'), $1, $2, $3, $4, 'staged', $5, $6, $7, $8, $9, $10, $10, $11, \
               $12, 'email', $13, true, $14, $15, $16, $17) RETURNING id"
        ))
        .bind(&d.to)
        .bind(&r.subject)
        .bind(n.delay_for.unwrap_or(120))
        .bind(dispatch_at)
        .bind(n.id)
        .bind(d.channel_id)
        .bind(context_id)
        .bind(context_type)
        .bind(d.user_id)
        .bind(now)
        .bind(&n.name)
        .bind(&r.url)
        .bind(&r.from_name)
        .bind(root_account_id)
        .bind(&r.body)
        .bind(&r.html_body)
        .bind(&r.reply_to_name)
        .fetch_one(&mut *tx)
        .await?;
        ids.push(id);
    }
    // `MessageDispatcher.batch_dispatch`: one DeliverWorker, or one deliver_batch job
    let (tag, handler) = match ids.as_slice() {
        [] => ("", String::new()),
        [id] => (
            "MessageDispatcher::DeliverWorker#perform",
            format!("--- !ruby/struct:MessageDispatcher::DeliverWorker\nmessage: !ruby/ActiveRecord:Message {id}\n"),
        ),
        many => {
            let t = now.format("%Y-%m-%d %H:%M:%S.%9f Z");
            let mut h = String::from("--- !ruby/struct:MessageDispatcher\nobject: !ruby/class 'MessageDispatcher'\nmethod: :deliver_batch\nargs:\n");
            for (i, id) in many.iter().enumerate() {
                let zone = if i == 0 { "&1 !ruby/object:ActiveSupport::TimeZone\n        name: Etc/UTC" } else { "*1" };
                h.push_str(&format!(
                    "{lead} !ruby/object:Message::Queued\n    id: {id}\n    created_at: !ruby/object:ActiveSupport::TimeWithZone\n      utc: {t}\n      zone: {zone}\n      time: {t}\n",
                    lead = if i == 0 { "- -" } else { "  -" }
                ));
            }
            h.push_str("kwargs: {}\nfail_cb: \npermanent_fail_cb: \nsender: \nsender_is_object: true\nsender_is_class: false\n");
            ("MessageDispatcher.deliver_batch", h)
        }
    };
    if !ids.is_empty() {
        sqlx::query(
            "INSERT INTO public.delayed_jobs (priority, attempts, handler, queue, run_at, created_at, updated_at, tag, max_attempts) \
             VALUES (25, 0, $1, 'canvas_queue', $2, $3, $3, $4, 15)",
        )
        .bind(handler)
        .bind(dispatch_at)
        .bind(now)
        .bind(tag)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(ids)
}

/// `Course#participants(by_date: true)`: `participating_admins_by_date` then
/// `participating_students_by_date`, each user once. Rails lists them without
/// ORDER BY; enrollment id order is the heap order of a fresh table.
pub async fn course_participants_by_date(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    let rows: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT e.user_id, e.type IN ('TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment') \
         FROM public.enrollments e JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.workflow_state = 'active' AND es.state = 'active' \
           AND e.type IN ('TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment', 'StudentEnrollment', 'StudentViewEnrollment') \
         ORDER BY e.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let mut out: Vec<i64> = Vec::new();
    for admins in [true, false] {
        for (u, a) in &rows {
            if *a == admins && !out.contains(u) {
                out.push(*u);
            }
        }
    }
    Ok(out)
}

/// Whether `content` is an active item of any module (its locks then depend on
/// module progress).
pub async fn in_any_module(pool: &PgPool, content_type: &str, content_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.content_tags WHERE content_type = $1 AND content_id = $2 \
         AND tag_type = 'context_module' AND workflow_state <> 'deleted')",
    )
    .bind(content_type)
    .bind(content_id)
    .fetch_one(pool)
    .await
}

/// What the appointment notifications read about an appointment group.
#[derive(Clone, Debug)]
pub struct AppointmentFacts {
    /// Active course contexts (`active_contexts.grep(Course)`), by id.
    pub course_ids: Vec<i64>,
    /// Any sub contexts (sections or a group set): not modeled.
    pub has_sub_contexts: bool,
    pub participants_per_appointment: Option<i32>,
}

pub async fn appointment_facts(pool: &PgPool, ag_id: i64) -> Result<AppointmentFacts, sqlx::Error> {
    let course_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT c.id FROM public.appointment_group_contexts agc JOIN public.courses c ON c.id = agc.context_id \
         WHERE agc.appointment_group_id = $1 AND agc.context_type = 'Course' AND c.workflow_state <> 'deleted' ORDER BY agc.id",
    )
    .bind(ag_id)
    .fetch_all(pool)
    .await?;
    let has_sub_contexts: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.appointment_group_sub_contexts WHERE appointment_group_id = $1)",
    )
    .bind(ag_id)
    .fetch_one(pool)
    .await?;
    let ppa: Option<i32> =
        sqlx::query_scalar("SELECT participants_per_appointment FROM public.appointment_groups WHERE id = $1")
            .bind(ag_id)
            .fetch_one(pool)
            .await?;
    Ok(AppointmentFacts { course_ids, has_sub_contexts, participants_per_appointment: ppa })
}

/// `contexts.map(&:participating_instructors).flatten.uniq`.
pub async fn course_instructor_ids(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    let mut out: Vec<i64> = Vec::new();
    for cid in course_ids {
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT e.user_id FROM public.enrollments e WHERE e.course_id = $1 AND e.workflow_state = 'active' \
             AND e.type IN ('TaEnrollment', 'TeacherEnrollment') ORDER BY e.id",
        )
        .bind(cid)
        .fetch_all(pool)
        .await?;
        for u in ids {
            if !out.contains(&u) {
                out.push(u);
            }
        }
    }
    Ok(out)
}

/// Whether anyone observes `user_id` in these courses (the observer recipients
/// aren't modeled).
pub async fn has_observers_of(pool: &PgPool, course_ids: &[i64], user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE course_id = ANY($1) AND type = 'ObserverEnrollment' \
         AND associated_user_id = $2 AND workflow_state <> 'deleted')",
    )
    .bind(course_ids)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `available_slots(current_only: true)`: open places across the group's
/// appointments that haven't ended.
/// `excluding` is a reservation about to be deleted.
pub async fn available_slots_current(
    pool: &PgPool,
    ag_id: i64,
    ppa: i32,
    now: NaiveDateTime,
    excluding: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(GREATEST(0, $2 - (SELECT count(*) FROM public.calendar_events ch \
           WHERE ch.parent_calendar_event_id = e.id AND ch.workflow_state <> 'deleted' AND ch.id <> $4))), 0)::bigint \
         FROM public.calendar_events e WHERE e.context_type = 'AppointmentGroup' AND e.context_id = $1 \
           AND e.workflow_state <> 'deleted' AND e.end_at >= $3",
    )
    .bind(ag_id)
    .bind(ppa as i64)
    .bind(now)
    .bind(excluding)
    .fetch_one(pool)
    .await
}

/// Whether messages for these users render in UTC: no user time zone and no
/// root account default time zone.
pub async fn renders_in_utc(pool: &PgPool, user_ids: &[i64], root_account_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM public.users WHERE id = ANY($1) AND time_zone IS NOT NULL) \
         AND NOT EXISTS (SELECT 1 FROM public.accounts WHERE id = $2 AND default_time_zone IS NOT NULL)",
    )
    .bind(user_ids)
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

pub async fn names(pool: &PgPool, table: &str, ids: &[i64]) -> Result<Vec<String>, sqlx::Error> {
    let mut out = Vec::new();
    for id in ids {
        let n: Option<String> = sqlx::query_scalar(&format!("SELECT name FROM public.{table} WHERE id = $1"))
            .bind(id)
            .fetch_optional(pool)
            .await?
            .flatten();
        out.push(n.unwrap_or_default());
    }
    Ok(out)
}

pub async fn course_root_account_id(pool: &PgPool, course_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT root_account_id FROM public.courses WHERE id = $1").bind(course_id).fetch_one(pool).await
}

pub async fn account_settings(pool: &PgPool, account_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT settings FROM public.accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// Any active observer enrollment in the course.
pub async fn course_has_observers(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE course_id = $1 AND type = 'ObserverEnrollment' \
         AND workflow_state NOT IN ('deleted', 'rejected', 'completed', 'inactive'))",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// Any role override of these permissions anywhere.
pub async fn role_overrides_any(pool: &PgPool, permissions: &[&str]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM public.role_overrides WHERE permission = ANY($1))")
        .bind(permissions)
        .fetch_one(pool)
        .await
}

/// `lock_all_announcements` on the course or anywhere up its account chain.
pub async fn course_locks_announcements(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.courses WHERE id = $1 AND settings LIKE '%lock_all_announcements%') \
         OR EXISTS (SELECT 1 FROM public.accounts WHERE settings LIKE '%lock_all_announcements%')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// Whether each user has an active student enrollment in the course.
pub async fn all_students(pool: &PgPool, course_id: i64, users: &[i64]) -> Result<bool, sqlx::Error> {
    let n: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT user_id) FROM public.enrollments WHERE course_id = $1 AND user_id = ANY($2) \
         AND workflow_state = 'active' AND type = 'StudentEnrollment'",
    )
    .bind(course_id)
    .bind(users)
    .fetch_one(pool)
    .await?;
    let mut distinct = users.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    Ok(n == distinct.len() as i64)
}

pub async fn course_available(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT workflow_state = 'available' FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|v| v.unwrap_or(false))
}

/// The active series head of a calendar event series.
pub async fn series_head_id(pool: &PgPool, series_uuid: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.calendar_events WHERE series_uuid = $1::uuid AND series_head IS TRUE \
         AND workflow_state <> 'deleted' ORDER BY id LIMIT 1",
    )
    .bind(series_uuid)
    .fetch_optional(pool)
    .await
}

/// `participating_students_by_date + participating_observers_by_date` for one
/// course, each user once (enrollment id order, as [`course_participants_by_date`]).
pub async fn course_students_and_observers_by_date(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    let rows: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT e.user_id, e.type = 'ObserverEnrollment' \
         FROM public.enrollments e JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.workflow_state = 'active' AND es.state = 'active' \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment', 'ObserverEnrollment') \
         ORDER BY e.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let mut out: Vec<i64> = Vec::new();
    for observers in [false, true] {
        for (u, o) in &rows {
            if *o == observers && !out.contains(u) {
                out.push(*u);
            }
        }
    }
    Ok(out)
}

/// `DiscussionTopic#subscribers` before `filter_message_users`: participants
/// subscribed outright, or with no choice made (`subscribed` nil) who have
/// posted (an entry or the topic itself), who still participate in the
/// context (`participating_users`: an `active_by_date` course enrollment or an
/// accepted group membership).
pub async fn topic_subscriber_ids(
    pool: &PgPool,
    topic_id: i64,
    context_type: &str,
    context_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    let participating = if context_type == "Group" {
        "SELECT gm.user_id FROM public.group_memberships gm WHERE gm.group_id = $2 AND gm.workflow_state = 'accepted'"
    } else {
        "SELECT e.user_id FROM public.enrollments e JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $2 AND es.state = 'active'"
    };
    sqlx::query_scalar(&format!(
        "SELECT p.user_id FROM public.discussion_topic_participants p \
         WHERE p.discussion_topic_id = $1 AND (p.subscribed IS TRUE OR (p.subscribed IS NULL AND ( \
           p.user_id IN (SELECT de.user_id FROM public.discussion_entries de WHERE de.discussion_topic_id = $1 AND de.user_id IS NOT NULL) \
           OR p.user_id = (SELECT t.user_id FROM public.discussion_topics t WHERE t.id = $1)))) \
           AND p.user_id IN ({participating}) \
         ORDER BY p.id"
    ))
    .bind(topic_id)
    .bind(context_id)
    .fetch_all(pool)
    .await
}

/// `course.participating_admins`: users with an active teacher, TA or designer
/// enrollment.
pub async fn course_participating_admin_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e WHERE e.course_id = $1 AND e.workflow_state = 'active' \
         AND e.type IN ('TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment') ORDER BY e.user_id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// An account's `allowed_services` and `settings` text.
pub async fn account_services_and_settings(
    pool: &PgPool,
    account_id: i64,
) -> Result<(Option<String>, Option<String>), sqlx::Error> {
    sqlx::query_as("SELECT allowed_services, settings FROM public.accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map(Option::unwrap_or_default)
}

/// `user.short_name`: the short name, else the name.
pub async fn user_short_name(pool: &PgPool, user_id: i64) -> Result<String, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT COALESCE(short_name, name) FROM public.users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map(|n| n.flatten().unwrap_or_default())
}

/// `course.filter_users_by_permission(users, :read_forum)` with no role
/// overrides: the users (in order) with a `not_inactive_by_date` enrollment
/// in the course.
pub async fn course_forum_readers(pool: &PgPool, course_id: i64, users: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    let ok: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM public.enrollments e JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = ANY($2) AND e.workflow_state <> 'deleted' AND es.restricted_access IS FALSE \
           AND es.state IN ('active', 'invited', 'completed', 'pending_invited', 'pending_active')",
    )
    .bind(course_id)
    .bind(users)
    .fetch_all(pool)
    .await?;
    Ok(users.iter().copied().filter(|u| ok.contains(u)).collect())
}
