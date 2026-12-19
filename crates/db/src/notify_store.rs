//! The rows `BroadcastPolicy` and `NotificationMessageCreator#create_message`
//! write for an immediate email notification: default notification policies,
//! staged `Message`s in their weekly partition, and each message's
//! `MessageDispatcher::DeliverWorker` job.
//!
//! Resolve overrides, recipient channels and daily limits before the caller writes.
//! The writer persists channel repairs and policy changes with their messages.

use chrono::{Datelike, Duration, NaiveDateTime};
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct Notification {
    pub id: i64,
    pub name: String,
    pub category: Option<String>,
    pub delay_for: Option<i32>,
}

/// `effective_policy_for` runs again in `build_delayed_message_for` when the
/// default policy `immediate_policy?` created is not immediate; the preloaded
/// policies miss the new row, so its second `create!` hits the unique index
/// and is rescued, using up one id. `immediate_policy?` creates none for a
/// pre-registered user or an unconfirmed channel ([`Plan::policy_burns`]).
async fn burn_duplicate_policy_id<'e, E: sqlx::PgExecutor<'e>>(ex: E, n: &Notification, burn: bool) -> Result<(), sqlx::Error> {
    let summarizable = !matches!(n.category.as_deref(), Some("Registration" | "Migration"));
    if burn && summarizable {
        sqlx::query("SELECT nextval(pg_get_serial_sequence('notification_policies', 'id'))").execute(ex).await?;
    }
    Ok(())
}

/// `BroadcastPolicy.notification_finder.by_name(name)`.
pub async fn notification_by_name(pool: &PgPool, name: &str) -> Result<Option<Notification>, sqlx::Error> {
    sqlx::query_as("SELECT id, name, category, delay_for FROM notifications WHERE name = $1 ORDER BY id LIMIT 1")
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
    /// Per policy: `immediate_policy?` created it, so a delayed frequency
    /// makes `build_delayed_message_for` try once more and burn an id.
    pub policy_burns: Vec<bool>,
    pub deliveries: Vec<Delivery>,
    pub channel_roots: Vec<(i64, Option<Vec<i64>>)>,
    pub bouncing: std::collections::HashSet<i64>,
    pub paths: std::collections::HashMap<i64, String>,
    pub nicknames: std::collections::HashMap<i64, String>,
    /// Daily or weekly summaries.
    pub summaries: Vec<Summary>,
    /// `build_dashboard_message_for`: users who get a dashboard stream item
    pub dashboard: Vec<i64>,
    /// Non-empty `users.locale` per recipient.
    pub user_locales: std::collections::HashMap<i64, String>,
}

/// The policy a summary hangs off: an existing row, or one this plan creates
/// (an index into [`Plan::policies`]).
#[derive(Clone, Copy, Debug)]
pub enum PolicyRef {
    Existing(i64),
    Override(i64),
    DailyLimit,
    New(usize),
}

/// One `DelayedMessage` to write.
#[derive(Clone, Debug)]
pub struct Summary {
    pub user_id: i64,
    pub channel_id: i64,
    pub frequency: &'static str,
    pub policy: PolicyRef,
    /// What `set_send_at` reads: the user's zone, and `pseudonym.account_id`.
    pub time_zone: Option<String>,
    pub pseudonym_account_id: Option<i64>,
}

/// `Notification.types_to_show_in_feed`: these build dashboard stream items.
pub const FEED_TYPES: &[&str] = &[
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
    time_zone: Option<String>,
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
    // `users.*`, as Rails selects: an id-only select can take an index-only
    // scan and come back in id order instead
    use sqlx::Row;
    let rows = sqlx::query(&format!("SELECT \"users\".* FROM \"users\" WHERE \"users\".\"id\" IN ({list})"))
        .fetch_all(pool)
        .await?;
    rows.iter().map(|r| r.try_get::<i64, _>("id")).collect()
}

/// The course and account come from the broadcast's data, not necessarily the asset.
/// A direct channel recipient bypasses `add_channel?` (Enrollment Registration).
pub async fn plan_for(
    pool: &PgPool,
    n: &Notification,
    users: &[i64],
    courses: &[i64],
    account: Option<i64>,
    direct: Option<i64>,
    now: Option<NaiveDateTime>,
) -> Result<Plan, sqlx::Error> {
    let category = n.category.as_deref().unwrap_or("");
    let is_registration = category == "Registration";
    let summarizable = !matches!(category, "Registration" | "Migration");
    let limit = crate::settings::get(pool, "max_messages_per_day_per_user").await?
        .map_or(500, |v| v.parse::<i64>().unwrap_or_default());
    // `build_dashboard_message_for` builds one when `dashboard? && show_in_feed?`
    // (`show_in_feed?` is also true for any TestImmediately notification), but
    // `Message#create_stream_items` writes a stream item only for a name in
    // `types_to_show_in_feed`; any other dashboard message writes nothing
    let feed = FEED_TYPES.contains(&n.name.as_str()) && !matches!(category, "Summaries" | "Alert");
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
        let user_shard = crate::shards::ActiveShard::for_parent(pool, uid).await?;
        let upool = &user_shard.pool;
        let luid = user_shard.stored(uid)?;
        let lcourses: Vec<i64> = courses.iter().map(|&c| user_shard.stored(c)).collect::<Result<_, _>>()?;
        let laccount = account.map(|a| user_shard.stored(a)).transpose()?;
        let Some(u) = sqlx::query_as::<_, UserRow>(
            "SELECT workflow_state, locale, root_account_ids, preferences, time_zone FROM users WHERE id = $1",
        )
        .bind(luid)
        .fetch_optional(upool)
        .await?
        else {
            continue;
        };
        // `BroadcastPolicy#broadcast` drops a `suspended?` user: every active
        // pseudonym is suspended
        let suspended: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pseudonyms WHERE user_id = $1 AND workflow_state <> 'deleted') \
               AND NOT EXISTS (SELECT 1 FROM pseudonyms WHERE user_id = $1 \
                 AND workflow_state NOT IN ('deleted', 'suspended'))",
        )
        .bind(luid)
        .fetch_one(upool)
        .await?;
        if suspended {
            continue;
        }
        let channels: Vec<ChannelRow> = sqlx::query_as(
            "SELECT id, path, path_type, workflow_state, bounce_count, root_account_ids \
             FROM communication_channels WHERE user_id = $1 AND workflow_state <> 'retired' \
             ORDER BY position, id",
        )
        .bind(luid)
        .fetch_all(upool)
        .await?;
        let ldirect = direct.map(|d| user_shard.stored(d)).transpose()?;
        let email_channel = channels.iter().find(|c| c.path_type == "email").map(|c| c.id);
        let active: Vec<&ChannelRow> = channels.iter().filter(|c| {
            if let Some(id) = ldirect {
                return id == c.id;
            }
            c.path_type != "sms" && (c.workflow_state == "active" || (is_registration && Some(c.id) == email_channel))
        }).collect();
        let dashboard = feed && u.workflow_state != "pre_registered";
        if active.is_empty() && !dashboard {
            continue;
        }
        if let Some(loc) = u.locale.filter(|s| !s.is_empty()) {
            out.user_locales.insert(uid, loc);
        }
        if let [course] = courses {
            if let Some(name) = crate::courses_rows::course_nickname_for_user(upool, luid, user_shard.stored(*course)?).await? {
                out.nicknames.insert(uid, name);
            }
        }
        // `Notification#default_frequency(user)` is never for these users
        let defaults_disabled = u
            .preferences
            .as_deref()
            .is_some_and(|p| p.lines().any(|l| l.trim() == ":default_notifications_disabled: true"));
        let disabled = summarizable && !lcourses.is_empty() && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM notification_policy_overrides o
             JOIN communication_channels c ON c.id = o.communication_channel_id
             WHERE c.user_id = $1 AND c.workflow_state <> 'retired' AND o.context_type = 'Course'
             AND o.context_id = ANY($2) AND o.notification_id IS NULL AND o.workflow_state = 'disabled')",
        ).bind(luid).bind(&lcourses).fetch_one(upool).await?;
        let user_has_policy: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM notification_policies p \
             JOIN communication_channels c ON c.id = p.communication_channel_id \
             WHERE c.user_id = $1 AND p.notification_id = $2)",
        )
        .bind(luid)
        .bind(n.id)
        .fetch_one(upool)
        .await?;
        let recent: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM messages WHERE user_id = $1 AND to_email \
             AND created_at > COALESCE($2, now() AT TIME ZONE 'UTC') - interval '24 hours'",
        ).bind(luid).bind(now).fetch_one(upool).await?;
        for c in active {
            let ret_cid = user_shard.returned(c.id)?;
            if c.root_account_ids != u.root_account_ids {
                out.channel_roots.push((ret_cid, u.root_account_ids.clone()));
            }
            if disabled {
                continue;
            }
            let registered = u.workflow_state != "pre_registered" && c.workflow_state != "unconfirmed";
            let (freq, policy) = if !summarizable {
                if !is_registration && !registered {
                    continue;
                }
                ("immediately", None)
            } else {
                let existing: Option<(i64, Option<String>, bool)> = sqlx::query_as(
                    "SELECT id, frequency, priority < 2 FROM (
                       SELECT id, frequency, CASE WHEN context_type = 'Course' THEN 0 ELSE 1 END AS priority
                       FROM notification_policy_overrides
                       WHERE communication_channel_id = $1 AND notification_id = $2 AND
                         ((context_type = 'Course' AND context_id = ANY($3)) OR (context_type = 'Account' AND context_id = $4))
                       UNION ALL
                       SELECT id, frequency, 2 FROM notification_policies
                       WHERE communication_channel_id = $1 AND notification_id = $2
                     ) policies ORDER BY priority, id LIMIT 1",
                ).bind(c.id).bind(n.id).bind(&lcourses).bind(laccount).fetch_optional(upool).await?;
                match existing {
                    Some((id, f, overridden)) => {
                        let id = user_shard.returned(id)?;
                        let freq = match f.as_deref() {
                            Some("immediately") => "immediately",
                            Some("daily") => "daily",
                            Some("weekly") => "weekly",
                            _ => "never",
                        };
                        (freq, Some(if overridden { PolicyRef::Override(id) } else { PolicyRef::Existing(id) }))
                    }
                    None if Some(c.id) == email_channel && !user_has_policy => {
                        let f = if defaults_disabled { "never" } else { default_frequency(category) };
                        out.policies.push((ret_cid, f));
                        out.policy_burns.push(registered && f != "immediately");
                        (f, Some(PolicyRef::New(out.policies.len() - 1)))
                    }
                    None => continue,
                }
            };
            let email = c.path_type == "email";
            let (frequency, policy) = if freq == "immediately" && (is_registration || registered) {
                let limited = summarizable && email && recent >= limit;
                if !limited {
                    out.deliveries.push(Delivery { user_id: uid, channel_id: ret_cid, to: c.path.clone() });
                    if !email {
                        out.paths.insert(ret_cid, c.path_type.clone());
                    }
                    if c.bounce_count >= 1 {
                        out.bouncing.insert(ret_cid);
                    }
                }
                if !(summarizable && email && (limited || c.bounce_count >= 1)) {
                    continue;
                }
                let daily: Option<i64> = sqlx::query_scalar(
                    "SELECT id FROM notification_policies WHERE communication_channel_id = $1
                     AND notification_id IS NULL AND frequency = 'daily' ORDER BY id LIMIT 1",
                ).bind(c.id).fetch_optional(upool).await?;
                let daily = daily.map(|id| user_shard.returned(id)).transpose()?;
                ("daily", daily.map_or(PolicyRef::DailyLimit, PolicyRef::Existing))
            } else if email && matches!(freq, "daily" | "weekly") {
                (freq, policy.expect("summary requires an effective policy"))
            } else {
                continue;
            };
            let pseudonym_account_id: Option<i64> = sqlx::query_scalar(
                "SELECT account_id FROM pseudonyms WHERE user_id = $1 AND workflow_state <> 'deleted'
                 ORDER BY position, id LIMIT 1",
            ).bind(luid).fetch_optional(upool).await?;
            let pseudonym_account_id = pseudonym_account_id.map(|a| user_shard.returned(a)).transpose()?;
            out.summaries.push(Summary {
                user_id: uid, channel_id: ret_cid, frequency, policy, time_zone: u.time_zone.clone(), pseudonym_account_id,
            });
        }
        if dashboard {
            out.dashboard.push(uid);
        }
    }
    Ok(out)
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

/// A summary's rendered parts (`parse!("summary")`) and its `set_send_at` time.
#[derive(Clone, Debug)]
pub struct SummaryText {
    pub subject: String,
    pub url: Option<String>,
    pub body: String,
    pub send_at: NaiveDateTime,
}

/// What a dashboard message's stream item says about its context
/// (`StreamItem#generate_data` for a `Message`).
#[derive(Clone, Debug)]
pub struct StreamCtx<'a> {
    /// `message.context_context`: the course of an assignment.
    pub context_type: &'a str,
    pub context_id: i64,
    /// `context.short_name`.
    pub short_name: &'a str,
}

/// `Notification#display_category`.
pub fn display_category(category: &str) -> &str {
    match category {
        "Student Appointment Signups" | "Appointment Availability" | "Appointment Signups"
        | "Appointment Cancelations" => "Calendar",
        c => c,
    }
}

/// The unsaved dashboard `Message`'s attributes as `StreamItem#generate_data`
/// stores them.
#[allow(clippy::too_many_arguments)]
fn dashboard_data(
    n: &Notification,
    context_type: &str,
    context_id: i64,
    root_account_id: Option<i64>,
    user_id: i64,
    user_short_name: &str,
    r: &Rendered,
    stream: &StreamCtx<'_>,
    with_context: bool,
) -> String {
    use canvas_core::yaml::Value as V;
    let s = |x: &str| V::Str(x.to_string());
    let opt = |x: &Option<String>| x.as_deref().map_or(V::Nil, s);
    let mut pairs: Vec<(&str, V)> = vec![
        ("id", V::Nil),
        ("to", s("dashboard")),
        ("from", V::Nil),
        ("subject", s(&r.subject)),
        ("body", s(&r.body)),
        ("delay_for", V::Int(n.delay_for.unwrap_or(120) as i64)),
        ("dispatch_at", V::Nil),
        ("sent_at", V::Nil),
        ("workflow_state", V::Nil),
        ("transmission_errors", V::Nil),
        ("is_bounced", V::Nil),
        ("notification_id", V::Int(n.id)),
        ("communication_channel_id", V::Nil),
        ("context_id", V::Int(context_id)),
        ("context_type", s(context_type)),
        ("user_id", V::Int(user_id)),
        ("created_at", V::Nil),
        ("updated_at", V::Nil),
        ("notification_name", s(&n.name)),
        ("url", opt(&r.url)),
        ("path_type", s("summary")),
        ("from_name", opt(&r.from_name)),
        ("to_email", V::Nil),
        ("html_body", s(&r.html_body)),
        ("root_account_id", root_account_id.map_or(V::Nil, V::Int)),
        ("reply_to_name", opt(&r.reply_to_name)),
        ("notification_category", n.category.as_deref().map_or(V::Nil, |c| s(display_category(c)))),
        ("context_short_name", s(stream.short_name)),
        ("type", s("Message")),
        ("user_short_name", s(user_short_name)),
    ];
    if !with_context {
        pairs.retain(|(k, _)| *k != "context_short_name");
    }
    canvas_core::yaml::encode(&V::Hash(pairs.into_iter().map(|(k, v)| (s(k), v)).collect()))
}

/// [`write`] plus the summaries and dashboard items a [`plan_with`] plan holds:
/// `summaries` lines up with `plan.summaries`, `dashboard` with `plan.dashboard`.
#[allow(clippy::too_many_arguments)]
pub async fn write_full(
    pool: &PgPool,
    n: &Notification,
    plan: &Plan,
    context_type: &str,
    context_id: i64,
    root_account_id: Option<i64>,
    rendered: &[Rendered],
    summaries: &[SummaryText],
    dashboard: &[Rendered],
    stream: &StreamCtx<'_>,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let ctx = WriteCtx { delayed: (context_type, context_id), asset_has_context: true };
    write_full_ctx(pool, n, plan, context_type, context_id, root_account_id, rendered, summaries, dashboard, stream, &ctx, now)
        .await
}

/// Where [`write_full_ctx`] hangs the rows that don't follow the message's asset.
pub struct WriteCtx<'a> {
    /// The delayed messages' context: the broadcasting record, which
    /// `filter_asset_by_recipient` doesn't swap.
    pub delayed: (&'a str, i64),
    /// False for an asset without a `context` (an `AssignmentOverride`): its stream
    /// items and their instances have none, nor a `context_short_name`.
    pub asset_has_context: bool,
}

/// Broadcasts with immediate and delayed channels, before optional dashboard dispatch.
#[allow(clippy::too_many_arguments)]
pub async fn write_messages(
    pool: &PgPool,
    n: &Notification,
    plan: &Plan,
    context_type: &str,
    context_id: i64,
    root_account_id: Option<i64>,
    rendered: &[Rendered],
    summaries: &[SummaryText],
    delayed: (&str, i64),
    now: NaiveDateTime,
    zone: (&str, NaiveDateTime),
) -> Result<Vec<i64>, sqlx::Error> {
    for (id, roots) in &plan.channel_roots {
        let mut scope = crate::shards::WriteScope::for_parent(pool, *id).await?;
        sqlx::query(
            "UPDATE communication_channels SET root_account_ids = $1, updated_at = $2
             WHERE id = $3 AND root_account_ids IS DISTINCT FROM $1",
        )
        .bind(roots)
        .bind(now)
        .bind(scope.stored(*id)?)
        .execute(&mut *scope.tx)
        .await?;
        scope.tx.commit().await?;
    }
    // `effective_policy_for` creates the default policies, and in test
    // `build_summary_for` saves each delayed message as it goes
    let mut policy_ids = Vec::with_capacity(plan.policies.len());
    for (i, &(cc, freq)) in plan.policies.iter().enumerate() {
        let mut scope = crate::shards::WriteScope::for_parent(pool, cc).await?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO notification_policies (notification_id, communication_channel_id, frequency, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $4) RETURNING id",
        )
        .bind(n.id)
        .bind(scope.stored(cc)?)
        .bind(freq)
        .bind(now)
        .fetch_one(&mut *scope.tx)
        .await?;
        burn_duplicate_policy_id(&mut *scope.tx, n, plan.policy_burns.get(i).copied().unwrap_or(false)).await?;
        let ret = scope.returned(id)?;
        scope.tx.commit().await?;
        policy_ids.push(ret);
    }
    for (sm, t) in plan.summaries.iter().zip(summaries) {
        let mut scope = crate::shards::WriteScope::for_parent(pool, sm.user_id).await?;
        let (policy_id, override_id) = match sm.policy {
            PolicyRef::Existing(id) => (Some(scope.stored(id)?), None),
            PolicyRef::New(i) => (Some(scope.stored(policy_ids[i])?), None),
            PolicyRef::Override(id) => (None, Some(scope.stored(id)?)),
            PolicyRef::DailyLimit => {
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO notification_policies (communication_channel_id, frequency, created_at, updated_at)
                     VALUES ($1, 'daily', $2, $2) RETURNING id",
                )
                .bind(scope.stored(sm.channel_id)?)
                .bind(now)
                .fetch_one(&mut *scope.tx)
                .await?;
                (Some(id), None)
            }
        };
        sqlx::query(
            "INSERT INTO delayed_messages (notification_id, notification_policy_id, context_id, context_type, \
               communication_channel_id, frequency, workflow_state, created_at, updated_at, send_at, link, name_of_topic, \
               summary, root_account_id, notification_policy_override_id) \
             VALUES ($1, $2, $3, $4, $5, $6, 'pending', $7, $7, $8, $9, $10, $11, $12, $13)",
        )
        .bind(n.id)
        .bind(policy_id)
        .bind(scope.stored(delayed.1)?)
        .bind(delayed.0)
        .bind(scope.stored(sm.channel_id)?)
        .bind(sm.frequency)
        .bind(now)
        .bind(t.send_at)
        .bind(&t.url)
        .bind(&t.subject)
        .bind(&t.body)
        .bind(root_account_id.map(|r| scope.stored(r)).transpose()?)
        .bind(override_id)
        .execute(&mut *scope.tx)
        .await?;
        scope.tx.commit().await?;
    }
    let immediate = Plan {
        deliveries: plan.deliveries.clone(),
        paths: plan.paths.clone(),
        bouncing: plan.bouncing.clone(),
        ..Plan::default()
    };
    write_in_zone(pool, n, &immediate, context_type, context_id, root_account_id, rendered, now, zone.0, zone.1).await
}

/// [`write_full`] with the delayed messages' and stream instances' contexts given.
#[allow(clippy::too_many_arguments)]
pub async fn write_full_ctx(
    pool: &PgPool,
    n: &Notification,
    plan: &Plan,
    context_type: &str,
    context_id: i64,
    root_account_id: Option<i64>,
    rendered: &[Rendered],
    summaries: &[SummaryText],
    dashboard: &[Rendered],
    stream: &StreamCtx<'_>,
    ctx: &WriteCtx<'_>,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let ids = write_messages(pool, n, plan, context_type, context_id, root_account_id, rendered, summaries, ctx.delayed, now, ("Etc/UTC", now)).await?;
    // `dispatch_dashboard_messages`: one `StreamItem` per message, then its instance
    // and the user touch (`StreamItem.generate_all`)
    for (&uid, r) in plan.dashboard.iter().zip(dashboard) {
        let mut scope = crate::shards::WriteScope::for_parent(pool, uid).await?;
        let luid = scope.stored(uid)?;
        let lctx = scope.stored(context_id)?;
        let lroot = root_account_id.map(|r| scope.stored(r)).transpose()?;
        let lstream_ctx = scope.stored(stream.context_id)?;
        let short: String = sqlx::query_scalar::<_, Option<String>>(
            "SELECT COALESCE(short_name, name) FROM users WHERE id = $1",
        )
        .bind(luid)
        .fetch_one(&mut *scope.tx)
        .await?
        .unwrap_or_default();
        let data = dashboard_data(n, context_type, lctx, lroot, luid, &short, r, stream, ctx.asset_has_context);
        let stream_ctx = ctx.asset_has_context.then_some((stream.context_type, lstream_ctx));
        let category = n.category.as_deref().map(display_category);
        let si: i64 = sqlx::query_scalar(
            "INSERT INTO stream_items (data, created_at, updated_at, context_type, context_id, asset_type, asset_id, \
               notification_category) VALUES ($1, $2, $2, $3, $4, 'Message', NULL, $5) RETURNING id",
        )
        .bind(&data)
        .bind(now)
        .bind(stream_ctx.map(|c| c.0))
        .bind(stream_ctx.map(|c| c.1))
        .bind(category)
        .fetch_one(&mut *scope.tx)
        .await?;
        sqlx::query(
            "INSERT INTO stream_item_instances (stream_item_id, user_id, hidden, workflow_state, context_type, context_id) \
             VALUES ($1, $2, false, NULL, $3, $4)",
        )
        .bind(si)
        .bind(luid)
        .bind(stream_ctx.map(|c| c.0))
        .bind(stream_ctx.map(|c| c.1))
        .execute(&mut *scope.tx)
        .await?;
        sqlx::query("UPDATE users SET updated_at = $1 WHERE id = $2").bind(now).bind(luid).execute(&mut *scope.tx).await?;
        scope.tx.commit().await?;
    }
    Ok(ids)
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
    write_in_zone(pool, n, plan, context_type, context_id, root_account_id,
                  rendered, now, "Etc/UTC", now).await
}

/// MessageDispatcher serializes the same instant twice, once in UTC and
/// once as the request zone's wall clock. The row timestamps stay in UTC.
#[allow(clippy::too_many_arguments)]
pub async fn write_in_zone(
    pool: &PgPool,
    n: &Notification,
    plan: &Plan,
    context_type: &str,
    context_id: i64,
    root_account_id: Option<i64>,
    rendered: &[Rendered],
    now: NaiveDateTime,
    zone_name: &str,
    local_now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let ctx_shard = canvas_core::id::GlobalId(context_id).shard();
    write_in_zone_dispatching_on(pool, n, plan, context_type, context_id, root_account_id, rendered, now, zone_name, local_now, ctx_shard).await
}

/// [`write_in_zone`] with the dispatch job on `dispatch_shard` (0: the
/// default shard), the shard active when Rails broadcast
#[allow(clippy::too_many_arguments)]
pub async fn write_in_zone_dispatching_on(
    pool: &PgPool,
    n: &Notification,
    plan: &Plan,
    context_type: &str,
    context_id: i64,
    root_account_id: Option<i64>,
    rendered: &[Rendered],
    now: NaiveDateTime,
    zone_name: &str,
    local_now: NaiveDateTime,
    dispatch_shard: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    use canvas_core::id::GlobalId;
    let cross_shard = GlobalId(context_id).shard() != 0
        || plan.deliveries.iter().any(|d| GlobalId(d.user_id).shard() != 0)
        || plan.policies.iter().any(|&(cc, _)| GlobalId(cc).shard() != 0)
        || plan.channel_roots.iter().any(|(cc, _)| GlobalId(*cc).shard() != 0);
    if !cross_shard {
        let mut tx = crate::shards::begin_write(pool).await?;
        let ids = write_on_zoned(&mut tx, n, plan, context_type, context_id, root_account_id, rendered, "email", now, zone_name, local_now).await?;
        tx.commit().await?;
        return Ok(ids);
    }
    for (id, roots) in &plan.channel_roots {
        let mut scope = crate::shards::WriteScope::for_parent(pool, *id).await?;
        sqlx::query(
            "UPDATE communication_channels SET root_account_ids = $1, updated_at = $2
             WHERE id = $3 AND root_account_ids IS DISTINCT FROM $1",
        )
        .bind(roots)
        .bind(now)
        .bind(scope.stored(*id)?)
        .execute(&mut *scope.tx)
        .await?;
        scope.tx.commit().await?;
    }
    for (i, &(cc, freq)) in plan.policies.iter().enumerate() {
        let mut scope = crate::shards::WriteScope::for_parent(pool, cc).await?;
        sqlx::query(
            "INSERT INTO notification_policies (notification_id, communication_channel_id, frequency, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $4)",
        )
        .bind(n.id)
        .bind(scope.stored(cc)?)
        .bind(freq)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
        burn_duplicate_policy_id(&mut *scope.tx, n, plan.policy_burns.get(i).copied().unwrap_or(false)).await?;
        scope.tx.commit().await?;
    }
    let iso = now.date().iso_week();
    let table = format!("messages_{}_{:02}", iso.year(), iso.week());
    let dispatch_at = n.delay_for.map(|d| now + Duration::seconds(d as i64)).unwrap_or(now);
    let mut ids = Vec::new();
    for (d, r) in plan.deliveries.iter().zip(rendered) {
        let path_type = plan.paths.get(&d.channel_id).map_or("email", String::as_str);
        let bounced = plan.bouncing.contains(&d.channel_id);
        let mut scope = crate::shards::WriteScope::for_parent(pool, d.user_id).await?;
        let id: i64 = sqlx::query_scalar(&format!(
            "INSERT INTO {table} (id, \"to\", subject, delay_for, dispatch_at, workflow_state, notification_id, \
               communication_channel_id, context_id, context_type, user_id, created_at, updated_at, notification_name, \
               url, path_type, from_name, to_email, root_account_id, body, html_body, reply_to_name) \
             VALUES (nextval('messages_id_seq'), $1, $2, $3, $4, $19, $5, $6, $7, $8, $9, $10, $10, $11, \
               $12, $18, $13, CASE WHEN $18 IN ('sms','email') THEN true END, $14, $15, $16, $17) RETURNING id"
        ))
        .bind(&d.to)
        .bind(&r.subject)
        .bind(n.delay_for.unwrap_or(120))
        .bind((!bounced).then_some(dispatch_at))
        .bind(n.id)
        .bind(scope.stored(d.channel_id)?)
        .bind(scope.stored(context_id)?)
        .bind(context_type)
        .bind(scope.stored(d.user_id)?)
        .bind(now)
        .bind(&n.name)
        .bind(&r.url)
        .bind(&r.from_name)
        .bind(root_account_id.map(|ra| scope.stored(ra)).transpose()?)
        .bind(if path_type == "email" {
            r.body.as_str()
        } else {
            r.body.rsplit_once("\n\n\n\n\n\n________________________________________\n\n").map_or(r.body.as_str(), |(body, _)| body)
        })
        .bind((path_type == "email").then_some(&r.html_body))
        .bind(&r.reply_to_name)
        .bind(path_type)
        .bind(if bounced { "bounced" } else { "staged" })
        .fetch_one(&mut *scope.tx)
        .await?;
        let ret = scope.returned(id)?;
        scope.tx.commit().await?;
        if !bounced {
            ids.push(ret);
        }
    }
    if !ids.is_empty() {
        let default_shard = crate::default_shard_id(pool).await?;
        let job_shard = if dispatch_shard != 0 { dispatch_shard } else { default_shard };
        let rel_ids: Vec<i64> = ids
            .iter()
            .map(|&id| crate::shards::relative_to(id, default_shard, job_shard))
            .collect::<Result<_, _>>()?;
        let mut jtx = crate::shards::job_transaction(pool).await?;
        enqueue_dispatch_on(&mut jtx, &rel_ids, dispatch_at, now, zone_name, local_now, (job_shard != 0).then_some(job_shard)).await?;
        jtx.commit().await?;
    }
    Ok(ids)
}

/// Stage messages and their dispatcher in the caller's transaction.
/// Registration broadcasts addressed directly to a channel have no policy
/// and can also be plain-text SMS or Slack deliveries.
#[allow(clippy::too_many_arguments)]
pub async fn write_on(
    conn: &mut sqlx::PgConnection,
    n: &Notification,
    plan: &Plan,
    context_type: &str,
    context_id: i64,
    root_account_id: Option<i64>,
    rendered: &[Rendered],
    path_type: &str,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    write_on_zoned(conn, n, plan, context_type, context_id, root_account_id, rendered, path_type, now, "Etc/UTC", now).await
}

async fn update_channel_roots(
    conn: &mut sqlx::PgConnection,
    plan: &Plan,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    for (id, roots) in &plan.channel_roots {
        sqlx::query(
            "UPDATE communication_channels SET root_account_ids = $1, updated_at = $2
             WHERE id = $3 AND root_account_ids IS DISTINCT FROM $1",
        ).bind(roots).bind(now).bind(id).execute(&mut *conn).await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn write_on_zoned(
    conn: &mut sqlx::PgConnection,
    n: &Notification,
    plan: &Plan,
    context_type: &str,
    context_id: i64,
    root_account_id: Option<i64>,
    rendered: &[Rendered],
    path_type: &str,
    now: NaiveDateTime,
    zone_name: &str,
    local_now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    update_channel_roots(conn, plan, now).await?;
    for (i, (cc, freq)) in plan.policies.iter().enumerate() {
        sqlx::query(
            "INSERT INTO notification_policies (notification_id, communication_channel_id, frequency, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $4)",
        )
        .bind(n.id)
        .bind(cc)
        .bind(freq)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        burn_duplicate_policy_id(&mut *conn, n, plan.policy_burns.get(i).copied().unwrap_or(false)).await?;
    }
    let iso = now.date().iso_week();
    let table = format!("messages_{}_{:02}", iso.year(), iso.week());
    let dispatch_at = n.delay_for.map(|d| now + Duration::seconds(d as i64)).unwrap_or(now);
    let mut ids = Vec::new();
    for (d, r) in plan.deliveries.iter().zip(rendered) {
        let path_type = plan.paths.get(&d.channel_id).map_or(path_type, String::as_str);
        let bounced = plan.bouncing.contains(&d.channel_id);
        let id: i64 = sqlx::query_scalar(&format!(
            "INSERT INTO {table} (id, \"to\", subject, delay_for, dispatch_at, workflow_state, notification_id, \
               communication_channel_id, context_id, context_type, user_id, created_at, updated_at, notification_name, \
               url, path_type, from_name, to_email, root_account_id, body, html_body, reply_to_name) \
             VALUES (nextval('messages_id_seq'), $1, $2, $3, $4, $19, $5, $6, $7, $8, $9, $10, $10, $11, \
               $12, $18, $13, CASE WHEN $18 IN ('sms','email') THEN true END, $14, $15, $16, $17) RETURNING id"
        ))
        .bind(&d.to)
        .bind(&r.subject)
        .bind(n.delay_for.unwrap_or(120))
        .bind((!bounced).then_some(dispatch_at))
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
        .bind(if path_type == "email" {
            r.body.as_str()
        } else {
            // Push uses the text template without the email layout or footer.
            r.body.rsplit_once("\n\n\n\n\n\n________________________________________\n\n").map_or(r.body.as_str(), |(body, _)| body)
        })
        .bind((path_type == "email").then_some(&r.html_body))
        .bind(&r.reply_to_name)
        .bind(path_type)
        .bind(if bounced { "bounced" } else { "staged" })
        .fetch_one(&mut *conn)
        .await?;
        if !bounced {
            ids.push(id);
        }
    }
    enqueue_dispatch(conn, &ids, dispatch_at, now, zone_name, local_now).await?;
    Ok(ids)
}

pub async fn enqueue_dispatch(
    conn: &mut sqlx::PgConnection,
    ids: &[i64],
    dispatch_at: NaiveDateTime,
    now: NaiveDateTime,
    zone_name: &str,
    local_now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    enqueue_dispatch_on(conn, ids, dispatch_at, now, zone_name, local_now, None).await
}

pub async fn enqueue_dispatch_on(
    conn: &mut sqlx::PgConnection,
    ids: &[i64],
    dispatch_at: NaiveDateTime,
    now: NaiveDateTime,
    zone_name: &str,
    local_now: NaiveDateTime,
    shard_id: Option<i64>,
) -> Result<(), sqlx::Error> {
    // `MessageDispatcher.batch_dispatch`: one DeliverWorker, or one deliver_batch job
    let (tag, handler) = match ids {
        [] => ("", String::new()),
        [id] => (
            "MessageDispatcher::DeliverWorker#perform",
            format!("--- !ruby/struct:MessageDispatcher::DeliverWorker\nmessage: !ruby/ActiveRecord:Message {id}\n"),
        ),
        many => {
            let t = now.format("%Y-%m-%d %H:%M:%S.%9f Z");
            let mut h = String::from("--- !ruby/struct:MessageDispatcher\nobject: !ruby/class 'MessageDispatcher'\nmethod: :deliver_batch\nargs:\n");
            let local = local_now.format("%Y-%m-%d %H:%M:%S.%9f Z");
            let first_zone = format!("&1 !ruby/object:ActiveSupport::TimeZone\n        name: {zone_name}");
            for (i, id) in many.iter().enumerate() {
                let zone = if i == 0 { first_zone.as_str() } else { "*1" };
                h.push_str(&format!(
                    "{lead} !ruby/object:Message::Queued\n    id: {id}\n    created_at: !ruby/object:ActiveSupport::TimeWithZone\n      utc: {t}\n      zone: {zone}\n      time: {local}\n",
                    lead = if i == 0 { "- -" } else { "  -" }
                ));
            }
            h.push_str("kwargs: {}\nfail_cb: \npermanent_fail_cb: \nsender: \nsender_is_object: true\nsender_is_class: false\n");
            ("MessageDispatcher.deliver_batch", h)
        }
    };
    if !ids.is_empty() {
        sqlx::query(
            "INSERT INTO delayed_jobs (priority, attempts, handler, queue, run_at, created_at, updated_at, tag, max_attempts, \
               shard_id) \
             VALUES (25, 0, $1, 'canvas_queue', $2, $3, $3, $4, 15, \
               COALESCE($5, (SELECT id FROM public.switchman_shards WHERE \"default\" LIMIT 1)))",
        )
        .bind(handler)
        .bind(dispatch_at)
        .bind(now)
        .bind(tag)
        .bind(shard_id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// `Course#participants(by_date: true)`: `participating_admins_by_date` then
/// `participating_students_by_date`, each user once. Rails lists them without
/// ORDER BY; enrollment id order is the heap order of a fresh table.
pub async fn course_participants_by_date(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    let rows: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT e.user_id, e.type IN ('TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment') \
         FROM enrollments e JOIN enrollment_states es ON es.enrollment_id = e.id \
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

/// `Course#participants(include_observers: true, by_date: true)`:
/// [`course_participants_by_date`], then `User.observing_students_in_course`
/// (active observer enrollments linked to those students) and
/// `User.observing_full_course` (active or invited observers with no linked
/// active or invited observer enrollment), each user once.
pub async fn course_participants_with_observers_by_date(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    course_participants_with_observers_by_date_excluding(pool, course_id, &[]).await
}

/// [`course_participants_with_observers_by_date`] with `excluded_user_ids`:
/// those students and the observers linked only through them are left out.
pub async fn course_participants_with_observers_by_date_excluding(
    pool: &PgPool,
    course_id: i64,
    excluded: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    let mut out = course_participants_by_date(pool, course_id).await?;
    if !excluded.is_empty() {
        let admins = course_participating_admin_ids(pool, course_id).await?;
        out.retain(|u| admins.contains(u) || !excluded.contains(u));
    }
    let students = participating_students_excluding(pool, course_id, excluded).await?;
    with_course_observers(pool, course_id, out, &students).await
}

/// AbstractAssignment#participants(include_observers: true, by_date: true).
/// Call after the overrides have been saved. Differentiated assignments use
/// active admins regardless of dates and only observers of visible students
/// plus observers who follow the entire course.
pub async fn assignment_participants(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    excluded: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if crate::assignments_store::assignment_visible_to_everyone(pool, assignment_id).await? {
        return course_participants_with_observers_by_date_excluding(pool, course_id, excluded).await;
    }
    let mut out = course_participating_admin_ids(pool, course_id).await?;
    let mut students = participating_students_excluding(pool, course_id, excluded).await?;
    let visible = crate::modules_rows::visible_students_for_assignment(pool, course_id, &students, assignment_id).await?;
    students.retain(|id| visible.contains(id));
    for id in &students {
        if !out.contains(id) {
            out.push(*id);
        }
    }
    with_course_observers(pool, course_id, out, &students).await
}

async fn participating_students_excluding(
    pool: &PgPool,
    course_id: i64,
    excluded: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    let mut students: Vec<i64> = sqlx::query_scalar(
        "SELECT e.user_id FROM enrollments e JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.workflow_state = 'active' AND es.state = 'active' \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') ORDER BY e.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    students.retain(|u| !excluded.contains(u));
    Ok(students)
}

async fn with_course_observers(
    pool: &PgPool,
    course_id: i64,
    mut out: Vec<i64>,
    students: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    let observers = observing_students_in_course(pool, students, &[course_id]).await?;
    let full: Vec<i64> = sqlx::query_scalar(
        "SELECT e.user_id FROM enrollments e WHERE e.type = 'ObserverEnrollment' AND e.course_id = $1 \
           AND e.workflow_state IN ('active', 'invited') AND NOT EXISTS (SELECT 1 FROM enrollments o \
             WHERE o.type = 'ObserverEnrollment' AND o.user_id = e.user_id AND o.course_id = e.course_id \
               AND o.workflow_state IN ('active', 'invited') AND o.associated_user_id IS NOT NULL) ORDER BY e.id",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for u in observers.into_iter().chain(full) {
        if !out.contains(&u) {
            out.push(u);
        }
    }
    Ok(out)
}

/// `Course#concluded?` with no enrollment type: completed, or past its own
/// `conclude_at` when restricted to course dates, else past the term's end.
pub async fn course_concluded(pool: &PgPool, course_id: i64, now: chrono::NaiveDateTime) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT c.workflow_state = 'completed' OR CASE WHEN c.conclude_at IS NOT NULL AND c.restrict_enrollments_to_course_dates \
           THEN c.conclude_at < $2 ELSE COALESCE(t.end_at < $2, false) END \
         FROM courses c LEFT JOIN enrollment_terms t ON t.id = c.enrollment_term_id WHERE c.id = $1",
    )
    .bind(course_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// What a group-context broadcast reads about the group.
#[derive(Clone, Debug)]
pub struct GroupFacts {
    pub name: String,
    /// `available?`
    pub available: bool,
    pub course_id: Option<i64>,
    pub root_account_id: i64,
}

pub async fn group_facts(pool: &PgPool, group_id: i64) -> Result<Option<GroupFacts>, sqlx::Error> {
    let row: Option<(Option<String>, String, String, i64, i64)> = sqlx::query_as(
        "SELECT name, workflow_state, context_type, context_id, root_account_id FROM groups WHERE id = $1",
    )
    .bind(group_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(name, state, ct, cid, root)| GroupFacts {
        name: name.unwrap_or_default(),
        available: state == "available",
        course_id: (ct == "Course").then_some(cid),
        root_account_id: root,
    }))
}

/// `Group#participants(include_observers: true)`: users with an accepted
/// membership, then (in a course group) their observers, each once.
pub async fn group_participants_with_observers(
    pool: &PgPool,
    group_id: i64,
    course_id: Option<i64>,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut out: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM group_memberships WHERE group_id = $1 AND workflow_state = 'accepted' \
         ORDER BY user_id",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;
    if let Some(c) = course_id {
        for u in observing_students_in_course(pool, &out.clone(), &[c]).await? {
            if !out.contains(&u) {
                out.push(u);
            }
        }
    }
    Ok(out)
}

/// Whether `content` is an active item of any module (its locks then depend on
/// module progress).
pub async fn in_any_module(pool: &PgPool, content_type: &str, content_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM content_tags WHERE content_type = $1 AND content_id = $2 \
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
    /// Active course contexts (`active_contexts.grep(Course)`), in `agc.id` order.
    pub course_ids: Vec<i64>,
    /// All course contexts (`contexts.grep(Course)`), in `agc.id` order.
    pub all_course_ids: Vec<i64>,
    /// `CourseSection` sub-contexts, in `agsc.id` order.
    pub section_ids: Vec<i64>,
    /// `GroupCategory` sub-context (if group signup): `(id, name)`.
    pub group_category: Option<(i64, String)>,
    pub participants_per_appointment: Option<i32>,
}

pub async fn appointment_facts(pool: &PgPool, ag_id: i64) -> Result<AppointmentFacts, sqlx::Error> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT c.id, c.workflow_state FROM appointment_group_contexts agc JOIN courses c ON c.id = agc.context_id \
         WHERE agc.appointment_group_id = $1 AND agc.context_type = 'Course' ORDER BY agc.id",
    )
    .bind(ag_id)
    .fetch_all(pool)
    .await?;
    let all_course_ids: Vec<i64> = rows.iter().map(|(id, _)| *id).collect();
    let course_ids: Vec<i64> = rows.into_iter().filter(|(_, s)| s != "deleted").map(|(id, _)| id).collect();
    let subs: Vec<(String, i64)> = sqlx::query_as(
        "SELECT sub_context_type, sub_context_id FROM appointment_group_sub_contexts \
         WHERE appointment_group_id = $1 ORDER BY id",
    )
    .bind(ag_id)
    .fetch_all(pool)
    .await?;
    let mut section_ids = Vec::new();
    let mut gc_id = None;
    for (st, sid) in subs {
        if st == "CourseSection" {
            section_ids.push(sid);
        } else if st == "GroupCategory" && gc_id.is_none() {
            gc_id = Some(sid);
        }
    }
    let group_category = match gc_id {
        Some(id) => {
            let name: Option<String> = sqlx::query_scalar("SELECT name FROM group_categories WHERE id = $1")
                .bind(id)
                .fetch_optional(pool)
                .await?
                .flatten();
            Some((id, name.unwrap_or_default()))
        }
        None => None,
    };
    let ppa: Option<i32> =
        sqlx::query_scalar("SELECT participants_per_appointment FROM appointment_groups WHERE id = $1")
            .bind(ag_id)
            .fetch_one(pool)
            .await?;
    Ok(AppointmentFacts { course_ids, all_course_ids, section_ids, group_category, participants_per_appointment: ppa })
}

/// `AppointmentGroup#possible_users`: students + observers in published courses
/// or selected sections, or accepted members of groups in the selected group
/// category.
pub async fn ag_possible_users(
    pool: &PgPool,
    course_ids: &[i64],
    section_ids: &[i64],
    group_category_id: Option<i64>,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut out: Vec<i64> = Vec::new();
    let mut push_uniq = |ids: Vec<i64>| {
        for u in ids {
            if !out.contains(&u) {
                out.push(u);
            }
        }
    };
    if let Some(gc_id) = group_category_id {
        let group_ids: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM groups WHERE group_category_id = $1 AND workflow_state <> 'deleted' ORDER BY id",
        )
        .bind(gc_id)
        .fetch_all(pool)
        .await?;
        for gid in group_ids {
            let members: Vec<i64> = sqlx::query_scalar(
                "SELECT DISTINCT gm.user_id FROM group_memberships gm \
                 WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' ORDER BY gm.user_id",
            )
            .bind(gid)
            .fetch_all(pool)
            .await?;
            push_uniq(members);
        }
        return Ok(out);
    }
    if !section_ids.is_empty() {
        for &sid in section_ids {
            let course_id: Option<i64> =
                sqlx::query_scalar("SELECT course_id FROM course_sections WHERE id = $1")
                    .bind(sid)
                    .fetch_optional(pool)
                    .await?;
            let Some(cid) = course_id else { continue };
            let students: Vec<i64> = sqlx::query_scalar(
                "SELECT e.user_id FROM enrollments e JOIN enrollment_states es ON es.enrollment_id = e.id \
                 WHERE e.course_id = $1 AND e.course_section_id = $2 AND e.workflow_state = 'active' AND es.state = 'active' \
                   AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') ORDER BY e.id",
            )
            .bind(cid)
            .bind(sid)
            .fetch_all(pool)
            .await?;
            let observers = observing_students_in_course(pool, &students, &[cid]).await?;
            push_uniq(students);
            push_uniq(observers);
        }
        return Ok(out);
    }
    for &cid in course_ids {
        let published: bool = sqlx::query_scalar(
            "SELECT workflow_state IN ('available', 'completed') FROM courses WHERE id = $1",
        )
        .bind(cid)
        .fetch_optional(pool)
        .await?
        .unwrap_or(false);
        if published {
            push_uniq(course_students_and_observers_by_date(pool, cid).await?);
        }
    }
    Ok(out)
}

/// `AppointmentGroup#instructors`: `contexts.map(&:participating_instructors)`,
/// restricted to `section_ids` when `participant_type == "User"` and sections
/// are selected.
pub async fn ag_instructor_ids(
    pool: &PgPool,
    course_ids: &[i64],
    section_ids: &[i64],
    is_group: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    if is_group || section_ids.is_empty() {
        return course_instructor_ids(pool, course_ids).await;
    }
    let mut out: Vec<i64> = Vec::new();
    for cid in course_ids {
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT e.user_id FROM enrollments e WHERE e.course_id = $1 AND e.workflow_state = 'active' \
             AND e.type IN ('TaEnrollment', 'TeacherEnrollment') \
             AND (e.limit_privileges_to_course_section IS NULL OR e.limit_privileges_to_course_section <> true \
                  OR e.course_section_id = ANY($2)) ORDER BY e.id",
        )
        .bind(cid)
        .bind(section_ids)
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

/// `AppointmentGroup#contexts_for_user(user).map(&:name).join(", ")`:
/// AG courses the user has an active student/observer enrollment in or a
/// currentish instructor/designer enrollment (`manage_calendar`) in, in
/// `Course.where(id:)` heap order.
pub async fn ag_contexts_for_user(
    pool: &PgPool,
    ag_course_ids: &[i64],
    user_id: i64,
) -> Result<String, sqlx::Error> {
    if ag_course_ids.is_empty() {
        return Ok(String::new());
    }
    let matched: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.course_id FROM enrollments e \
         WHERE e.user_id = $1 AND e.course_id = ANY($2) AND e.workflow_state = 'active' \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment', 'ObserverEnrollment', \
                          'TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')",
    )
    .bind(user_id)
    .bind(ag_course_ids)
    .fetch_all(pool)
    .await?;
    if matched.is_empty() {
        return Ok(String::new());
    }
    let list = matched.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
    let rows: Vec<Option<String>> = sqlx::query_scalar(&format!(
        "SELECT \"courses\".\"name\" FROM \"public\".\"courses\" WHERE \"courses\".\"id\" IN ({list})"
    ))
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|n| n.unwrap_or_default()).collect::<Vec<_>>().join(", "))
}

/// `Group#participants.map(&:name)` in Postgres's `DISTINCT` order (matching
/// `participating_users.distinct.all`).
pub async fn group_member_names(pool: &PgPool, group_id: i64) -> Result<Vec<String>, sqlx::Error> {
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT DISTINCT u.id, u.name FROM users u \
         INNER JOIN group_memberships gm ON u.id = gm.user_id \
         WHERE gm.group_id = $1 AND gm.workflow_state = 'accepted' \
         ORDER BY u.id",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(_, n)| n.unwrap_or_default()).collect())
}

/// Whether `user_id`'s `participant_for` group in `group_category_id` is
/// `group_id`.
pub async fn user_group_in_category(
    pool: &PgPool,
    user_id: i64,
    group_category_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT g.id FROM groups g INNER JOIN group_memberships gm ON gm.group_id = g.id \
         WHERE gm.user_id = $1 AND gm.workflow_state = 'accepted' AND g.workflow_state <> 'deleted' \
           AND g.group_category_id = $2 ORDER BY g.id LIMIT 1",
    )
    .bind(user_id)
    .bind(group_category_id)
    .fetch_optional(pool)
    .await
}

/// Whether any course in `course_ids` has `workflow_state = 'available'`.
pub async fn course_any_available(pool: &PgPool, course_ids: &[i64]) -> Result<bool, sqlx::Error> {
    if course_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM courses WHERE id = ANY($1) AND workflow_state = 'available')",
    )
    .bind(course_ids)
    .fetch_one(pool)
    .await
}

/// What a `CourseSection`-context broadcast reads about the section.
#[derive(Clone, Debug)]
pub struct SectionFacts {
    pub name: String,
    pub course_id: i64,
    pub available: bool,
    pub root_account_id: i64,
}

pub async fn section_facts(pool: &PgPool, section_id: i64) -> Result<Option<SectionFacts>, sqlx::Error> {
    let row: Option<(Option<String>, i64, String, i64)> = sqlx::query_as(
        "SELECT s.name, s.course_id, c.workflow_state, c.root_account_id \
         FROM course_sections s JOIN courses c ON c.id = s.course_id WHERE s.id = $1",
    )
    .bind(section_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(name, course_id, state, root_account_id)| SectionFacts {
        name: name.unwrap_or_default(),
        course_id,
        available: state == "available",
        root_account_id,
    }))
}

/// `CourseSection#participants(include_observers: true, by_date: true)`:
/// `participating_students_by_date + participating_admins_by_date +
/// participating_observers_by_date`.
pub async fn section_participants_with_observers_by_date(
    pool: &PgPool,
    section_id: i64,
    course_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    let students: Vec<i64> = sqlx::query_scalar(
        "SELECT e.user_id FROM enrollments e JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.course_section_id = $2 AND e.workflow_state = 'active' AND es.state = 'active' \
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') ORDER BY e.id",
    )
    .bind(course_id)
    .bind(section_id)
    .fetch_all(pool)
    .await?;
    let admins: Vec<i64> = sqlx::query_scalar(
        "SELECT e.user_id FROM enrollments e JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.workflow_state = 'active' AND es.state = 'active' \
           AND e.type IN ('TaEnrollment', 'TeacherEnrollment', 'DesignerEnrollment') \
           AND (e.course_section_id = $2 OR NOT COALESCE(e.limit_privileges_to_course_section, false)) ORDER BY e.id",
    )
    .bind(course_id)
    .bind(section_id)
    .fetch_all(pool)
    .await?;
    let observers = observing_students_in_course(pool, &students, &[course_id]).await?;
    let mut out = Vec::new();
    for u in students.into_iter().chain(admins).chain(observers) {
        if !out.contains(&u) {
            out.push(u);
        }
    }
    Ok(out)
}

/// `contexts.map(&:participating_instructors).flatten.uniq`.
pub async fn course_instructor_ids(pool: &PgPool, course_ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    let mut out: Vec<i64> = Vec::new();
    for cid in course_ids {
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT e.user_id FROM enrollments e WHERE e.course_id = $1 AND e.workflow_state = 'active' \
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
        "SELECT EXISTS (SELECT 1 FROM enrollments WHERE course_id = ANY($1) AND type = 'ObserverEnrollment' \
         AND associated_user_id = $2 AND workflow_state <> 'deleted')",
    )
    .bind(course_ids)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `User.observing_students_in_course(observee_ids, course_ids)`: users with an
/// active observer enrollment linked to one of them, each once.
pub async fn observing_students_in_course(
    pool: &PgPool,
    observee_ids: &[i64],
    course_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM enrollments WHERE type = 'ObserverEnrollment' AND course_id = ANY($1) \
         AND associated_user_id = ANY($2) AND workflow_state = 'active' ORDER BY id",
    )
    .bind(course_ids)
    .bind(observee_ids)
    .fetch_all(pool)
    .await?;
    let mut out: Vec<i64> = Vec::new();
    for u in ids {
        if !out.contains(&u) {
            out.push(u);
        }
    }
    Ok(out)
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
        "SELECT COALESCE(SUM(GREATEST(0, $2 - (SELECT count(*) FROM calendar_events ch \
           WHERE ch.parent_calendar_event_id = e.id AND ch.workflow_state <> 'deleted' AND ch.id <> $4))), 0)::bigint \
         FROM calendar_events e WHERE e.context_type = 'AppointmentGroup' AND e.context_id = $1 \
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
        "SELECT NOT EXISTS (SELECT 1 FROM users WHERE id = ANY($1) AND time_zone IS NOT NULL) \
         AND NOT EXISTS (SELECT 1 FROM accounts WHERE id = $2 AND default_time_zone IS NOT NULL)",
    )
    .bind(user_ids)
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

pub async fn names(pool: &PgPool, table: &str, ids: &[i64]) -> Result<Vec<String>, sqlx::Error> {
    let mut out = Vec::new();
    for id in ids {
        let n: Option<String> = sqlx::query_scalar(&format!("SELECT name FROM {table} WHERE id = $1"))
            .bind(id)
            .fetch_optional(pool)
            .await?
            .flatten();
        out.push(n.unwrap_or_default());
    }
    Ok(out)
}

pub async fn course_root_account_id(pool: &PgPool, course_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT root_account_id FROM courses WHERE id = $1").bind(course_id).fetch_one(pool).await
}

pub async fn account_settings(pool: &PgPool, account_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT settings FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// Any active observer enrollment in the course.
pub async fn course_has_observers(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM enrollments WHERE course_id = $1 AND type = 'ObserverEnrollment' \
         AND workflow_state NOT IN ('deleted', 'rejected', 'completed', 'inactive'))",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// Any role override of these permissions anywhere.
pub async fn role_overrides_any(pool: &PgPool, permissions: &[&str]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM role_overrides WHERE permission = ANY($1))")
        .bind(permissions)
        .fetch_one(pool)
        .await
}

/// `lock_all_announcements` on the course or anywhere up its account chain.
pub async fn course_locks_announcements(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM courses WHERE id = $1 AND settings LIKE '%lock_all_announcements%') \
         OR EXISTS (SELECT 1 FROM accounts WHERE settings LIKE '%lock_all_announcements%')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// Whether each user has an active student enrollment in the course.
pub async fn all_students(pool: &PgPool, course_id: i64, users: &[i64]) -> Result<bool, sqlx::Error> {
    let n: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT user_id) FROM enrollments WHERE course_id = $1 AND user_id = ANY($2) \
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
    sqlx::query_scalar("SELECT workflow_state = 'available' FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(|v| v.unwrap_or(false))
}

/// The active series head of a calendar event series.
pub async fn series_head_id(pool: &PgPool, series_uuid: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM calendar_events WHERE series_uuid = $1::uuid AND series_head IS TRUE \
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
         FROM enrollments e JOIN enrollment_states es ON es.enrollment_id = e.id \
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
        "SELECT gm.user_id FROM group_memberships gm WHERE gm.group_id = $2 AND gm.workflow_state = 'accepted'"
    } else {
        "SELECT e.user_id FROM enrollments e JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $2 AND es.state = 'active'"
    };
    sqlx::query_scalar(&format!(
        "SELECT p.user_id FROM discussion_topic_participants p \
         WHERE p.discussion_topic_id = $1 AND (p.subscribed IS TRUE OR (p.subscribed IS NULL AND ( \
           p.user_id IN (SELECT de.user_id FROM discussion_entries de WHERE de.discussion_topic_id = $1 AND de.user_id IS NOT NULL) \
           OR p.user_id = (SELECT t.user_id FROM discussion_topics t WHERE t.id = $1)))) \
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
        "SELECT DISTINCT e.user_id FROM enrollments e WHERE e.course_id = $1 AND e.workflow_state = 'active' \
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
    sqlx::query_as("SELECT allowed_services, settings FROM accounts WHERE id = $1")
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map(Option::unwrap_or_default)
}

/// `user.short_name`: the short name, else the name.
pub async fn user_short_name(pool: &PgPool, user_id: i64) -> Result<String, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>(
        "SELECT COALESCE(short_name, name) FROM users WHERE id = $1",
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
        "SELECT DISTINCT e.user_id FROM enrollments e JOIN enrollment_states es ON es.enrollment_id = e.id \
         WHERE e.course_id = $1 AND e.user_id = ANY($2) AND e.workflow_state <> 'deleted' AND es.restricted_access IS FALSE \
           AND es.state IN ('active', 'invited', 'completed', 'pending_invited', 'pending_active')",
    )
    .bind(course_id)
    .bind(users)
    .fetch_all(pool)
    .await?;
    Ok(users.iter().copied().filter(|u| ok.contains(u)).collect())
}

/// Whether `infer_locale` could pick a locale other than the default for a
/// message in this course: a course locale, or any account default locale.
pub async fn course_locale_set(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM courses WHERE id = $1 AND locale IS NOT NULL AND locale <> '') \
         OR EXISTS (SELECT 1 FROM accounts WHERE default_locale IS NOT NULL AND default_locale <> '')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// A course's `name` and `course_code` (`short_name`).
pub async fn course_names(pool: &PgPool, course_id: i64) -> Result<(String, String), sqlx::Error> {
    let row: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT name, course_code FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_optional(pool)
            .await?;
    let (name, code) = row.unwrap_or_default();
    Ok((name.unwrap_or_default(), code.unwrap_or_default()))
}

/// Returns `(course.locale, Account.recursive_default_locale_for_id(course.account_id))`
/// for `LocaleSelection#infer_locale`.
pub async fn course_default_locale(
    pool: &PgPool,
    course_id: i64,
) -> Result<(Option<String>, Option<String>), sqlx::Error> {
    let row: Option<(Option<String>, i64)> =
        sqlx::query_as("SELECT locale, account_id FROM courses WHERE id = $1")
            .bind(course_id)
            .fetch_optional(pool)
            .await?;
    let Some((course_locale, mut acct_id)) = row else {
        return Ok((None, None));
    };
    let course_locale = course_locale.filter(|s| !s.is_empty());
    let mut acct_locale = None;
    for _ in 0..32 {
        let a: Option<(Option<String>, Option<i64>)> = sqlx::query_as(
            "SELECT default_locale, parent_account_id FROM accounts WHERE id = $1",
        )
        .bind(acct_id)
        .fetch_optional(pool)
        .await?;
        let Some((dl, parent)) = a else { break };
        if let Some(loc) = dl.filter(|s| !s.is_empty()) {
            acct_locale = Some(loc);
            break;
        }
        let Some(p) = parent else { break };
        if p == acct_id {
            break;
        }
        acct_id = p;
    }
    Ok((course_locale, acct_locale))
}

/// `DiscussionTopic#users_with_section_visibility`: users in `user_ids` who are
/// enrolled (active/pending) in any of `section_ids`, or are non-section-limited
/// instructors in `course_id`.
pub async fn announcement_section_users(
    pool: &PgPool,
    course_id: i64,
    section_ids: &[i64],
    user_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    let allowed: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.user_id FROM enrollments e \
         WHERE e.course_id = $1 \
           AND e.workflow_state IN ('active', 'invited', 'creation_pending') \
           AND e.user_id = ANY($2) \
           AND (e.course_section_id = ANY($3) \
                OR (e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment') \
                    AND COALESCE(e.limit_privileges_to_course_section, false) IS FALSE))",
    )
    .bind(course_id)
    .bind(user_ids)
    .bind(section_ids)
    .fetch_all(pool)
    .await?;
    Ok(user_ids.iter().copied().filter(|u| allowed.contains(u)).collect())
}

/// `User#email`: the path of the user's first unretired email channel.
pub async fn user_primary_email(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT path FROM communication_channels \
         WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired' \
         ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `User#avatar_url` (stored `avatar_image_url` column).
pub async fn user_avatar_url(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar::<_, Option<String>>("SELECT avatar_image_url FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

/// `(assignment_id, anonymous_state)` on a `discussion_topics` row.
pub async fn topic_assignment_and_anon(
    pool: &PgPool,
    topic_id: i64,
) -> Result<(Option<i64>, Option<String>), sqlx::Error> {
    sqlx::query_as("SELECT assignment_id, anonymous_state FROM discussion_topics WHERE id = $1")
        .bind(topic_id)
        .fetch_optional(pool)
        .await
        .map(Option::unwrap_or_default)
}

fn to_base36(mut n: i64) -> String {
    if n <= 0 {
        return "0".to_string();
    }
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut buf = Vec::new();
    while n > 0 {
        buf.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    buf.reverse();
    String::from_utf8(buf).unwrap_or_default()
}

/// `DiscussionEntry#author_name` for an anonymous topic (when `current_user` is nil,
/// as during `Message#parse!`): teachers/TAs/designers keep `short_name`, while
/// students become `"Anonymous <base36(discussion_topic_participant.id)>"`.
pub async fn anonymous_entry_author_name(
    pool: &PgPool,
    topic_id: i64,
    course_id: Option<i64>,
    author_id: i64,
) -> Result<String, sqlx::Error> {
    if let Some(cid) = course_id {
        let is_staff: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM enrollments e \
             JOIN courses c ON c.id = e.course_id \
             WHERE e.course_id = $1 AND e.user_id = $2 \
               AND e.workflow_state <> 'deleted' AND c.workflow_state <> 'deleted' \
               AND e.type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment'))",
        )
        .bind(cid)
        .bind(author_id)
        .fetch_one(pool)
        .await?;
        if is_staff {
            return user_short_name(pool, author_id).await;
        }
    }
    let dtp_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM discussion_topic_participants \
         WHERE discussion_topic_id = $1 AND user_id = $2 ORDER BY id LIMIT 1",
    )
    .bind(topic_id)
    .bind(author_id)
    .fetch_optional(pool)
    .await?;
    Ok(match dtp_id {
        Some(id) => format!("Anonymous {}", to_base36(id)),
        None => "Anonymous ".to_string(),
    })
}

/// `DiscussionTopic#filter_message_users` for a graded topic (`for_assignment?`):
/// keeps students with visibility on `assignment_id`, participating course admins,
/// and participating observers (unlinked or linked to a visible student).
pub async fn graded_topic_allowed_subscribers(
    pool: &PgPool,
    course_id: i64,
    assignment_id: i64,
    user_ids: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    let only_overrides: bool = sqlx::query_scalar(
        "SELECT COALESCE(only_visible_to_overrides, false) FROM assignments WHERE id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?
    .unwrap_or(false);

    let students: Vec<i64> = if !only_overrides {
        sqlx::query_scalar(
            "SELECT DISTINCT e.user_id FROM enrollments e \
             WHERE e.course_id = $1 AND e.type = 'StudentEnrollment' \
               AND e.workflow_state IN ('active', 'invited', 'creation_pending')",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT DISTINCT e.user_id FROM enrollments e \
             WHERE e.course_id = $1 AND e.type = 'StudentEnrollment' \
               AND e.workflow_state IN ('active', 'invited', 'creation_pending') \
               AND ( \
                 EXISTS (SELECT 1 FROM assignment_overrides ao \
                         WHERE ao.assignment_id = $2 AND ao.workflow_state = 'active' \
                           AND ao.set_type = 'CourseSection' AND ao.set_id = e.course_section_id) \
                 OR EXISTS (SELECT 1 FROM assignment_overrides ao \
                            JOIN assignment_override_students aos ON aos.assignment_override_id = ao.id \
                            WHERE ao.assignment_id = $2 AND ao.workflow_state = 'active' \
                              AND ao.set_type = 'ADHOC' AND aos.workflow_state = 'active' \
                              AND aos.user_id = e.user_id) \
               )",
        )
        .bind(course_id)
        .bind(assignment_id)
        .fetch_all(pool)
        .await?
    };
    let admins = course_participating_admin_ids(pool, course_id).await?;
    let obs_rows: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT e.user_id, e.associated_user_id FROM enrollments e \
         WHERE e.course_id = $1 AND e.type = 'ObserverEnrollment' \
           AND e.workflow_state IN ('active', 'invited', 'creation_pending')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    let mut obs_map: std::collections::HashMap<i64, Vec<i64>> = std::collections::HashMap::new();
    for (oid, sid) in obs_rows {
        let entry = obs_map.entry(oid).or_default();
        if let Some(s) = sid {
            entry.push(s);
        }
    }
    Ok(user_ids
        .iter()
        .copied()
        .filter(|uid| {
            students.contains(uid)
                || admins.contains(uid)
                || obs_map
                    .get(uid)
                    .is_some_and(|sids| sids.is_empty() || sids.iter().any(|s| students.contains(s)))
        })
        .collect())
}


