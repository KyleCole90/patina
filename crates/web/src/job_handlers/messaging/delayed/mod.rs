//! Generic `DelayedNotification.process` and `DelayedNotification#process`
//! across all polymorphic assets and all 88 notification templates in
//! `app/messages/`.

pub(super) mod ctx;
mod tpl_auth;
mod tpl_calendar;
mod tpl_courses;
mod tpl_discussions;
mod tpl_files;
mod tpl_grading;
mod tpl_social;

use std::collections::{HashMap, HashSet};

use canvas_core::id::IDS_PER_SHARD;
use canvas_core::yaml::Value as Y;
use canvas_db::PgPool;
use canvas_db::notify_store::{self, Notification};
use canvas_jobs::ruby::RubyValue as R;
use canvas_jobs::worker::{Env, JobError};
use canvas_policy::facts::Settings;
use canvas_web_core::notifications as mail;
use canvas_web_core::routes::calendar::tz::CalTz;
use chrono::{Datelike, Duration, NaiveDateTime};

use self::ctx::{DataMap, PathKind, Recipient, RenderCtx, RenderedParts};
use super::{dispatch, job_error};

const MAX_MESSAGE_BYTES: usize = 65_535;

/// `DelayedNotification.process(asset, notification, recipient_keys, data = {}, **kwargs)`
pub(super) async fn process_class(
    env: &Env<'_>,
    shard_id: Option<i64>,
    args: &[R],
    kwargs: &[(String, R)],
) -> Result<(), JobError> {
    let (asset_class, asset_id) = match args.first() {
        Some(R::ActiveRecord { class, id }) => (class.trim_start_matches("::").to_owned(), *id),
        Some(R::Nil) | None => return Ok(()),
        other => return Err(JobError::new(format!("unsupported asset arg: {other:?}"))),
    };
    let notif = resolve_notification(env, args.get(1)).await?;
    let Some(notif) = notif else {
        return Ok(());
    };
    let recipient_keys = parse_recipient_keys(args.get(2));
    let data = build_data_map(args.get(3), kwargs);

    process_notification(env, shard_id, &asset_class, asset_id, &notif, &recipient_keys, &data)
        .await
}

/// `DelayedNotification#process`
pub(super) async fn process_instance(
    env: &Env<'_>,
    shard_id: Option<i64>,
    delayed_notification_id: i64,
) -> Result<(), JobError> {
    let row: Option<(String, i64, i64, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT asset_type, asset_id, notification_id, recipient_keys, workflow_state
           FROM delayed_notifications WHERE id = $1",
    )
    .bind(delayed_notification_id)
    .fetch_optional(env.pool)
    .await?;
    let Some((asset_type, asset_id, notification_id, keys_yaml, _state)) = row else {
        return Ok(());
    };
    let notif = load_notification_by_id(env, notification_id).await?;
    let Some(notif) = notif else {
        mark_delayed_notification(env.pool, delayed_notification_id, "processed", env.now()).await?;
        return Ok(());
    };
    let recipient_keys = parse_yaml_recipient_keys(keys_yaml.as_deref());
    let data = DataMap::new(R::Hash(Vec::new()));
    match process_notification(
        env,
        shard_id,
        asset_type.trim_start_matches("::"),
        asset_id,
        &notif,
        &recipient_keys,
        &data,
    )
    .await
    {
        Ok(()) => {
            mark_delayed_notification(env.pool, delayed_notification_id, "processed", env.now())
                .await?;
            Ok(())
        }
        Err(e) => {
            tracing::error!(
                delayed_notification_id,
                "delayed notification processing failed: {}",
                e.message
            );
            let _ = mark_delayed_notification(
                env.pool,
                delayed_notification_id,
                "errored",
                env.now(),
            )
            .await;
            Ok(())
        }
    }
}

async fn mark_delayed_notification(
    pool: &PgPool,
    id: i64,
    state: &str,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    sqlx::query("UPDATE delayed_notifications SET workflow_state = $2, updated_at = $3 WHERE id = $1")
        .bind(id)
        .bind(state)
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

async fn resolve_notification(
    env: &Env<'_>,
    arg: Option<&R>,
) -> Result<Option<NotificationRow>, JobError> {
    match arg {
        Some(R::ActiveRecord { id, .. }) => load_notification_by_id(env, *id).await,
        Some(R::Int(id)) => load_notification_by_id(env, *id).await,
        Some(R::UInt(id)) => load_notification_by_id(env, *id as i64).await,
        Some(R::Str(name)) => load_notification_by_name(env, name).await,
        _ => Ok(None),
    }
}

#[derive(Debug, Clone)]
struct NotificationRow {
    notif: Notification,
    subject: Option<String>,
}

async fn load_notification_by_id(
    env: &Env<'_>,
    id: i64,
) -> Result<Option<NotificationRow>, JobError> {
    let login = env.login_pool();
    let row: Option<(i64, String, Option<String>, Option<i32>, Option<String>)> = sqlx::query_as(
        "SELECT id, name, category, delay_for, subject FROM notifications WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&login)
    .await?;
    Ok(row.map(|(id, name, category, delay_for, subject)| NotificationRow {
        notif: Notification {
            id,
            name,
            category,
            delay_for,
        },
        subject,
    }))
}

async fn load_notification_by_name(
    env: &Env<'_>,
    name: &str,
) -> Result<Option<NotificationRow>, JobError> {
    let login = env.login_pool();
    let row: Option<(i64, String, Option<String>, Option<i32>, Option<String>)> = sqlx::query_as(
        "SELECT id, name, category, delay_for, subject FROM notifications WHERE name = $1 ORDER BY id LIMIT 1",
    )
    .bind(name)
    .fetch_optional(&login)
    .await?;
    Ok(row.map(|(id, name, category, delay_for, subject)| NotificationRow {
        notif: Notification {
            id,
            name,
            category,
            delay_for,
        },
        subject,
    }))
}

#[derive(Debug, Clone)]
enum RecipientKey {
    User(i64),
    Channel(i64),
}

fn parse_recipient_keys(arg: Option<&R>) -> Vec<RecipientKey> {
    let items = match arg {
        Some(R::Array(arr)) => arr.as_slice(),
        Some(single) if !matches!(single, R::Nil) => std::slice::from_ref(single),
        _ => return Vec::new(),
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            R::Str(s) => {
                if let Some(k) = parse_key_str(s) {
                    out.push(k);
                }
            }
            R::Int(id) => out.push(RecipientKey::User(*id)),
            R::UInt(id) => out.push(RecipientKey::User(*id as i64)),
            R::ActiveRecord { class, id } => {
                let c = class.trim_start_matches("::");
                if c == "CommunicationChannel" {
                    out.push(RecipientKey::Channel(*id));
                } else if c == "User" {
                    out.push(RecipientKey::User(*id));
                }
            }
            _ => {}
        }
    }
    out
}

fn parse_yaml_recipient_keys(raw: Option<&str>) -> Vec<RecipientKey> {
    let Some(s) = raw.filter(|v| !v.trim().is_empty()) else {
        return Vec::new();
    };
    let Ok(val) = canvas_core::yaml::decode(s) else {
        return Vec::new();
    };
    match val {
        Y::Array(seq) => seq
            .iter()
            .filter_map(|item| match item {
                Y::Str(k) => parse_key_str(k),
                Y::Int(id) => Some(RecipientKey::User(*id)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_key_str(s: &str) -> Option<RecipientKey> {
    let (prefix, id_str) = s.rsplit_once('_')?;
    let id = id_str.parse::<i64>().ok()?;
    match prefix {
        "user" => Some(RecipientKey::User(id)),
        "communication_channel" => Some(RecipientKey::Channel(id)),
        _ => None,
    }
}

fn build_data_map(arg: Option<&R>, kwargs: &[(String, R)]) -> DataMap {
    let mut pairs: Vec<(R, R)> = match arg {
        Some(R::Hash(h)) => h.clone(),
        _ => Vec::new(),
    };
    if pairs.is_empty() && !kwargs.is_empty() {
        for (k, v) in kwargs {
            pairs.push((R::Symbol(k.clone()), v.clone()));
        }
    }
    DataMap::new(R::Hash(pairs))
}

#[derive(Debug, Clone)]
struct AssetContext {
    root_account_id: Option<i64>,
    context_type: Option<String>,
    context_id: Option<i64>,
    context_name: Option<String>,
    context_short_name: Option<String>,
    course_id: Option<i64>,
    asset_has_context: bool,
}

async fn resolve_asset_context(
    pool: &PgPool,
    asset_class: &str,
    asset_id: i64,
    data: &DataMap,
) -> Result<AssetContext, JobError> {
    let data_root = data.i64("root_account_id");
    let data_course = data
        .i64("course_id")
        .or_else(|| data.i64s("course_ids").into_iter().next());

    let mut ctx_type: Option<String> = None;
    let mut ctx_id: Option<i64> = None;
    let mut root_aid: Option<i64> = None;
    let mut asset_has_context = true;

    match asset_class {
        "Course" => {
            ctx_type = Some("Course".into());
            ctx_id = Some(asset_id);
        }
        "Group" => {
            ctx_type = Some("Group".into());
            ctx_id = Some(asset_id);
        }
        "Account" => {
            ctx_type = Some("Account".into());
            ctx_id = Some(asset_id);
        }
        "User" => {
            ctx_type = Some("User".into());
            ctx_id = Some(asset_id);
        }
        "Assignment" | "SubAssignment" => {
            let r: Option<(Option<String>, i64)> =
                sqlx::query_as("SELECT context_type, context_id FROM assignments WHERE id = $1")
                    .bind(asset_id)
                    .fetch_optional(pool)
                    .await
                    ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "AssignmentOverride" => {
            asset_has_context = false;
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT a.context_type, a.context_id FROM assignment_overrides ao
                   JOIN assignments a ON a.id = ao.assignment_id WHERE ao.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "AssignmentGroup" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT context_type, context_id FROM assignment_groups WHERE id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "Submission" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT a.context_type, a.context_id FROM submissions s
                   JOIN assignments a ON a.id = s.assignment_id WHERE s.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "SubmissionComment" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT a.context_type, a.context_id FROM submission_comments sc
                   JOIN submissions s ON s.id = sc.submission_id
                   JOIN assignments a ON a.id = s.assignment_id WHERE sc.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "Quizzes::QuizSubmission" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT q.context_type, q.context_id FROM quiz_submissions qs
                   JOIN quizzes q ON q.id = qs.quiz_id WHERE qs.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "Quizzes::QuizRegrade" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT q.context_type, q.context_id FROM quiz_regrades qr
                   JOIN quizzes q ON q.id = qr.quiz_id WHERE qr.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "AssessmentRequest" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT a.context_type, a.context_id FROM assessment_requests ar
                   JOIN submissions s ON s.id = ar.asset_id
                   JOIN assignments a ON a.id = s.assignment_id WHERE ar.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "RubricAssessment" => {
            asset_has_context = false;
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT rass.context_type, rass.context_id FROM rubric_assessments ra
                   JOIN rubric_associations rass ON rass.id = ra.rubric_association_id
                  WHERE ra.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "RubricAssociation" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT context_type, context_id FROM rubric_associations WHERE id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "DiscussionTopic" | "Announcement" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT context_type, context_id FROM discussion_topics WHERE id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "DiscussionEntry" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT dt.context_type, dt.context_id FROM discussion_entries de
                   JOIN discussion_topics dt ON dt.id = de.discussion_topic_id WHERE de.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "Mention" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT dt.context_type, dt.context_id FROM mentions m
                   JOIN discussion_entries de ON de.id = m.discussion_entry_id
                   JOIN discussion_topics dt ON dt.id = de.discussion_topic_id WHERE m.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "ReportedReply" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT dt.context_type, dt.context_id FROM reported_replies rr
                   JOIN discussion_entries de ON de.id = rr.discussion_entry_id
                   JOIN discussion_topics dt ON dt.id = de.discussion_topic_id WHERE rr.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "ConversationMessage" => {
            let r: Option<(Option<String>, Option<i64>, Option<String>)> = sqlx::query_as(
                "SELECT c.context_type, c.context_id, cm.root_account_ids
                   FROM conversation_messages cm
                   JOIN conversations c ON c.id = cm.conversation_id
                  WHERE cm.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci, roots)) = r {
                ctx_type = ct;
                ctx_id = ci;
                root_aid = roots.as_deref().and_then(|raw| {
                    raw.split(|c: char| !c.is_ascii_digit())
                        .find_map(|tok| tok.parse::<i64>().ok())
                });
            }
        }
        "Enrollment" | "StudentEnrollment" | "TeacherEnrollment" | "TaEnrollment"
        | "DesignerEnrollment" | "ObserverEnrollment" => {
            let r: Option<(i64, Option<i64>)> =
                sqlx::query_as("SELECT course_id, root_account_id FROM enrollments WHERE id = $1")
                    .bind(asset_id)
                    .fetch_optional(pool)
                    .await
                    ?;
            if let Some((cid, ra)) = r {
                ctx_type = Some("Course".into());
                ctx_id = Some(cid);
                root_aid = ra;
            }
        }
        "AccountUser" => {
            let r: Option<i64> =
                sqlx::query_scalar("SELECT account_id FROM account_users WHERE id = $1")
                    .bind(asset_id)
                    .fetch_optional(pool)
                    .await
                    ?;
            if let Some(aid) = r {
                ctx_type = Some("Account".into());
                ctx_id = Some(aid);
            }
        }
        "AccountNotification" => {
            let r: Option<i64> =
                sqlx::query_scalar("SELECT account_id FROM account_notifications WHERE id = $1")
                    .bind(asset_id)
                    .fetch_optional(pool)
                    .await
                    ?;
            if let Some(aid) = r {
                ctx_type = Some("Account".into());
                ctx_id = Some(aid);
            }
        }
        "WikiPage" => {
            let r: Option<(Option<String>, i64)> =
                sqlx::query_as("SELECT context_type, context_id FROM wiki_pages WHERE id = $1")
                    .bind(asset_id)
                    .fetch_optional(pool)
                    .await
                    ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct.unwrap_or_else(|| "Course".into()));
                ctx_id = Some(ci);
            }
        }
        "CalendarEvent" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT context_type, context_id FROM calendar_events WHERE id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = ct;
                ctx_id = Some(ci);
            }
        }
        "AppointmentGroup" => {
            let r: Option<(String, i64)> = sqlx::query_as(
                "SELECT context_type, context_id FROM appointment_group_contexts
                  WHERE appointment_group_id = $1 ORDER BY id LIMIT 1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct);
                ctx_id = Some(ci);
            }
        }
        "Collaboration" => {
            let r: Option<(Option<String>, i64)> =
                sqlx::query_as("SELECT context_type, context_id FROM collaborations WHERE id = $1")
                    .bind(asset_id)
                    .fetch_optional(pool)
                    .await
                    ?;
            if let Some((ct, ci)) = r {
                ctx_type = ct;
                ctx_id = Some(ci);
            }
        }
        "Collaborator" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT c.context_type, c.context_id FROM collaborators col
                   JOIN collaborations c ON c.id = col.collaboration_id WHERE col.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = ct;
                ctx_id = Some(ci);
            }
        }
        "GroupMembership" => {
            let r: Option<i64> =
                sqlx::query_scalar("SELECT group_id FROM group_memberships WHERE id = $1")
                    .bind(asset_id)
                    .fetch_optional(pool)
                    .await
                    ?;
            if let Some(gid) = r {
                ctx_type = Some("Group".into());
                ctx_id = Some(gid);
            }
        }
        "Attachment" => {
            let r: Option<(Option<String>, i64)> =
                sqlx::query_as("SELECT context_type, context_id FROM attachments WHERE id = $1")
                    .bind(asset_id)
                    .fetch_optional(pool)
                    .await
                    ?;
            if let Some((ct, ci)) = r {
                ctx_type = ct;
                ctx_id = Some(ci);
            }
        }
        "ContentExport" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT context_type, context_id FROM content_exports WHERE id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = ct;
                ctx_id = Some(ci);
            }
        }
        "ContentMigration" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT context_type, context_id FROM content_migrations WHERE id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = ct;
                ctx_id = Some(ci);
            }
        }
        "AccountReport" => {
            let r: Option<i64> =
                sqlx::query_scalar("SELECT account_id FROM account_reports WHERE id = $1")
                    .bind(asset_id)
                    .fetch_optional(pool)
                    .await
                    ?;
            if let Some(aid) = r {
                ctx_type = Some("Account".into());
                ctx_id = Some(aid);
            }
        }
        "WebConference" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT context_type, context_id FROM web_conferences WHERE id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = ct;
                ctx_id = Some(ci);
            }
        }
        "MasterCourses::MasterMigration" => {
            asset_has_context = false;
            let r: Option<i64> = sqlx::query_scalar(
                "SELECT mt.course_id FROM master_courses_master_migrations mm
                   JOIN master_courses_master_templates mt ON mt.id = mm.master_template_id
                  WHERE mm.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some(cid) = r {
                ctx_type = Some("Course".into());
                ctx_id = Some(cid);
            }
        }
        "Folder" => {
            let r: Option<(Option<String>, i64)> = sqlx::query_as(
                "SELECT context_type, context_id FROM folders WHERE id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = ct;
                ctx_id = Some(ci);
            }
        }
        "MasterCourses::ChildSubscription" => {
            let r: Option<(String, i64)> = sqlx::query_as(
                "SELECT child_type, child_id FROM master_courses_child_subscriptions WHERE id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((ct, ci)) = r {
                ctx_type = Some(ct);
                ctx_id = Some(ci);
            }
        }
        "Pseudonym" => {
            let r: Option<i64> =
                sqlx::query_scalar("SELECT account_id FROM pseudonyms WHERE id = $1")
                    .bind(asset_id)
                    .fetch_optional(pool)
                    .await
                    ?;
            if let Some(aid) = r {
                ctx_type = Some("Account".into());
                ctx_id = Some(aid);
            }
        }
        "CommunicationChannel" => {
            let r: Option<Option<Vec<i64>>> = sqlx::query_scalar(
                "SELECT root_account_ids FROM communication_channels WHERE id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            root_aid = r.flatten().and_then(|v| v.into_iter().next());
        }
        "Alert" => {
            let r: Option<(Option<String>, Option<i64>)> =
                sqlx::query_as("SELECT context_type, context_id FROM alerts WHERE id = $1")
                    .bind(asset_id)
                    .fetch_optional(pool)
                    .await
                    ?;
            if let Some((ct, ci)) = r {
                ctx_type = ct;
                ctx_id = ci;
            }
        }
        _ => {}
    }

    let mut context_name = None;
    let mut context_short_name = None;
    if let (Some(ct), Some(ci)) = (ctx_type.as_deref(), ctx_id) {
        match ct {
            "Course" => {
                let row: Option<(Option<String>, Option<String>, Option<i64>)> = sqlx::query_as(
                    "SELECT name, course_code, root_account_id FROM courses WHERE id = $1",
                )
                .bind(ci)
                .fetch_optional(pool)
                .await
                ?;
                if let Some((name, code, ra)) = row {
                    context_short_name = code.filter(|s| !s.is_empty()).or_else(|| name.clone());
                    context_name = name;
                    if root_aid.is_none() {
                        root_aid = ra;
                    }
                }
            }
            "Group" => {
                let row: Option<(Option<String>, Option<i64>)> =
                    sqlx::query_as("SELECT name, root_account_id FROM groups WHERE id = $1")
                        .bind(ci)
                        .fetch_optional(pool)
                        .await
                        ?;
                if let Some((name, ra)) = row {
                    context_short_name = name.clone();
                    context_name = name;
                    if root_aid.is_none() {
                        root_aid = ra;
                    }
                }
            }
            "Account" => {
                let row: Option<(Option<String>, Option<i64>)> = sqlx::query_as(
                    "SELECT name, COALESCE(root_account_id, id) FROM accounts WHERE id = $1",
                )
                .bind(ci)
                .fetch_optional(pool)
                .await
                ?;
                if let Some((name, ra)) = row {
                    context_short_name = name.clone();
                    context_name = name;
                    if root_aid.is_none() {
                        root_aid = ra;
                    }
                }
            }
            "User" => {
                let row: Option<(Option<String>, Option<String>)> =
                    sqlx::query_as("SELECT name, short_name FROM users WHERE id = $1")
                        .bind(ci)
                        .fetch_optional(pool)
                        .await
                        ?;
                if let Some((name, short)) = row {
                    context_short_name = short.or_else(|| name.clone());
                    context_name = name;
                }
            }
            _ => {}
        }
    }

    let course_id = if ctx_type.as_deref() == Some("Course") {
        ctx_id
    } else {
        data_course
    };
    let root_account_id = root_aid.or(data_root);

    Ok(AssetContext {
        root_account_id,
        context_type: ctx_type,
        context_id: ctx_id,
        context_name,
        context_short_name,
        course_id,
        asset_has_context,
    })
}

fn notification_slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_us = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_us = false;
        } else if !prev_us && !out.is_empty() {
            out.push('_');
            prev_us = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out
}

async fn render_template(
    slug: &str,
    path: PathKind,
    ctx: &RenderCtx<'_>,
    default_subject: Option<&str>,
) -> Result<RenderedParts, JobError> {
    if let Some(p) = tpl_auth::render(ctx, slug, path).await? {
        return Ok(p);
    }
    if let Some(p) = tpl_courses::render(ctx, slug, path).await? {
        return Ok(p);
    }
    if let Some(p) = tpl_grading::render(slug, path, ctx).await? {
        return Ok(p);
    }
    if let Some(p) = tpl_discussions::render(ctx, slug, path).await? {
        return Ok(p);
    }
    if let Some(p) = tpl_social::render(ctx, slug, path).await? {
        return Ok(p);
    }
    if let Some(p) = tpl_calendar::render(ctx, slug, path).await? {
        return Ok(p);
    }
    if let Some(p) = tpl_files::render(ctx, slug, path).await? {
        return Ok(p);
    }

    let ext = match path {
        PathKind::Email => "email",
        PathKind::Summary => "summary",
        PathKind::Sms => "sms",
        PathKind::Slack => "slack",
        PathKind::Push => "email",
    };
    Ok(RenderedParts {
        subject: default_subject.unwrap_or("No Subject").to_owned(),
        body: String::new(),
        html_body: String::new(),
        url: None,
        transmission_errors: Some(format!("couldn't find app/messages/{slug}.{ext}.erb")),
    })
}

/// `Messages::NameHelper#from_name` & `#reply_to_name`, plus `Message#infer_from_name`.
async fn infer_names(
    pool: &PgPool,
    notif: &Notification,
    asset_class: &str,
    asset_id: i64,
    recipient_id: i64,
    asset_ctx: &AssetContext,
    course_nickname: Option<&str>,
    default_email_name: &str,
) -> Result<(Option<String>, Option<String>), JobError> {
    let name = notif.name.as_str();
    let author_asset = matches!(
        name,
        "Conversation Message" | "Submission Comment" | "Submission Comment For Teacher"
    );
    let user_asset = matches!(
        name,
        "Assignment Submitted"
            | "Assignment Resubmitted"
            | "Discussion Mention"
            | "New Discussion Entry"
    );
    let named_source = author_asset || user_asset;

    let mut helper_from: Option<String> = None;
    let mut helper_reply: Option<String> = None;

    if named_source {
        let mut resolved: Option<String> = None;
        if asset_class == "DiscussionEntry" {
            let row: Option<(Option<i64>, Option<String>, Option<String>)> = sqlx::query_as(
                "SELECT de.user_id, dt.anonymous_state,
                        (SELECT COALESCE(u.short_name, u.name) FROM users u WHERE u.id = de.user_id)
                   FROM discussion_entries de
                   JOIN discussion_topics dt ON dt.id = de.discussion_topic_id
                  WHERE de.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((_, anon, short)) = row {
                if anon.as_deref().is_some_and(|s| s == "full_anonymity" || s == "partial_anonymity") {
                    resolved = Some("Anonymous User".into());
                } else {
                    resolved = short;
                }
            }
        } else if asset_class == "Mention" {
            let short: Option<String> = sqlx::query_scalar(
                "SELECT COALESCE(u.short_name, u.name)
                   FROM mentions m
                   JOIN discussion_entries de ON de.id = m.discussion_entry_id
                   JOIN users u ON u.id = de.user_id
                  WHERE m.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?
            .flatten();
            resolved = short;
        } else if asset_class == "ConversationMessage" {
            let short: Option<String> = sqlx::query_scalar(
                "SELECT COALESCE(u.short_name, u.name)
                   FROM conversation_messages cm
                   JOIN users u ON u.id = cm.author_id
                  WHERE cm.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?
            .flatten();
            resolved = short;
        } else if asset_class == "SubmissionComment" {
            let row: Option<(Option<i64>, Option<bool>, Option<bool>, Option<String>)> =
                sqlx::query_as(
                    "SELECT sc.author_id, a.anonymous_grading, a.anonymous_peer_reviews,
                            (SELECT COALESCE(u.short_name, u.name) FROM users u WHERE u.id = sc.author_id)
                       FROM submission_comments sc
                       JOIN submissions s ON s.id = sc.submission_id
                       JOIN assignments a ON a.id = s.assignment_id
                      WHERE sc.id = $1",
                )
                .bind(asset_id)
                .fetch_optional(pool)
                .await
                ?;
            if let Some((aid, anon_g, anon_p, short)) = row {
                let anon = anon_g.unwrap_or(false) || anon_p.unwrap_or(false);
                if anon && aid != Some(recipient_id) {
                    resolved = Some("Anonymous User".into());
                } else {
                    resolved = short;
                }
            }
        } else if asset_class == "Submission" {
            let row: Option<(i64, Option<bool>, Option<String>)> = sqlx::query_as(
                "SELECT s.user_id, a.anonymous_grading,
                        (SELECT COALESCE(u.short_name, u.name) FROM users u WHERE u.id = s.user_id)
                   FROM submissions s
                   JOIN assignments a ON a.id = s.assignment_id
                  WHERE s.id = $1",
            )
            .bind(asset_id)
            .fetch_optional(pool)
            .await
            ?;
            if let Some((uid, anon_g, short)) = row {
                if anon_g.unwrap_or(false) && uid != recipient_id {
                    resolved = Some("Anonymous User".into());
                } else {
                    resolved = short;
                }
            }
        }
        let trunc = resolved.map(|s| mail::truncate_text(&s, 50));
        if let Some(ref f) = trunc {
            helper_reply = Some(format!("{f} via Canvas Notifications"));
        }
        helper_from = trunc;
    }

    let category = notif.category.as_deref().unwrap_or("");
    let is_dashboard = !matches!(
        category,
        "Migration" | "Registration" | "Summaries" | "Alert"
    );

    let from_name = if category == "Summaries" {
        Some(default_email_name.to_owned())
    } else if let Some(ref hf) = helper_from.as_deref().filter(|s| !s.is_empty()) {
        Some((*hf).to_owned())
    } else if is_dashboard
        && asset_ctx.asset_has_context
        && asset_ctx.context_type.as_deref().is_some_and(|t| t != "Account")
        && asset_ctx.context_name.as_deref().is_some_and(|n| !n.is_empty())
    {
        if asset_ctx.context_type.as_deref() == Some("Course") {
            Some(
                course_nickname
                    .map(str::to_owned)
                    .or_else(|| asset_ctx.context_name.clone())
                    .unwrap_or_else(|| default_email_name.to_owned()),
            )
        } else {
            asset_ctx.context_name.clone()
        }
    } else {
        Some(default_email_name.to_owned())
    };

    Ok((from_name, helper_reply))
}

#[derive(Debug, Clone)]
struct ChannelRow {
    id: i64,
    user_id: i64,
    path: String,
    path_type: String,
    workflow_state: String,
    bounce_count: i32,
    root_account_ids: Option<Vec<i64>>,
}

async fn load_user_recipient(
    pool: &PgPool,
    uid: i64,
) -> Result<Option<(Recipient, Option<Vec<i64>>)>, JobError> {
    let row: Option<(
        i64,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<Vec<i64>>,
    )> = sqlx::query_as(
        "SELECT id, name, short_name, workflow_state, locale, time_zone, preferences, root_account_ids
           FROM users WHERE id = $1",
    )
    .bind(uid)
    .fetch_optional(pool)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let name = r.1.unwrap_or_default();
    let short_name = r.2.filter(|s| !s.is_empty()).unwrap_or_else(|| name.clone());
    let email: String = sqlx::query_scalar::<_, Option<String>>(
        "SELECT path FROM communication_channels
          WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired'
          ORDER BY position, id LIMIT 1",
    )
    .bind(uid)
    .fetch_optional(pool)
    .await?
    .flatten()
    .unwrap_or_default();
    let primary_domain: Option<String> = None;
    Ok(Some((
        Recipient {
            id: r.0,
            name,
            short_name,
            email,
            workflow_state: r.3,
            locale: r.4,
            time_zone: r.5,
            preferences: r.6,
            primary_domain,
        },
        r.7,
    )))
}

async fn account_settings(
    pool: &PgPool,
    account_id: Option<i64>,
) -> Result<(Settings, Option<String>, Option<String>), JobError> {
    let Some(aid) = account_id else {
        return Ok((Settings::default(), None, None));
    };
    let row: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT settings, default_time_zone, default_locale FROM accounts WHERE id = $1",
    )
    .bind(aid)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        Some((s, tz, loc)) => (Settings::parse(s.as_deref()), tz, loc),
        None => (Settings::default(), None, None),
    })
}

fn truncate_invalid(s: String) -> String {
    if s.len() > MAX_MESSAGE_BYTES {
        "message preview unavailable".to_owned()
    } else {
        s
    }
}

async fn process_notification(
    env: &Env<'_>,
    shard_id: Option<i64>,
    asset_class: &str,
    asset_id: i64,
    notif_row: &NotificationRow,
    recipient_keys: &[RecipientKey],
    data: &DataMap,
) -> Result<(), JobError> {
    if recipient_keys.is_empty() {
        return Ok(());
    }
    let notif = &notif_row.notif;
    let pool = env.pool;
    let now = env.now();
    let asset_ctx = resolve_asset_context(pool, asset_class, asset_id, data).await?;

    let default_root_id: i64 = match asset_ctx.root_account_id {
        Some(id) => id,
        None => sqlx::query_scalar::<_, i64>(
            "SELECT id FROM accounts WHERE parent_account_id IS NULL ORDER BY id LIMIT 1",
        )
        .fetch_optional(pool)
        .await?
        .unwrap_or(1),
    };

    let (root_settings, root_tz, root_locale) =
        account_settings(pool, Some(default_root_id)).await?;

    // Check root account notification suppression
    if let Some(suppressed) = root_settings.get("suppressed_notifications") {
        let is_suppressed = suppressed
            .as_vec()
            .is_some_and(|v| v.iter().any(|item| item.as_str() == Some(notif.name.as_str())))
            || suppressed.as_str().is_some_and(|s| s.contains(&notif.name));
        if is_suppressed {
            return Ok(());
        }
    }

    let custom_logo = root_settings
        .get("email_logo")
        .and_then(|y| y.as_str())
        .map(str::to_owned);
    let allow_scores_in_emails = root_settings
        .get("allow_sending_scores_in_emails")
        .is_none_or(|y| y.as_bool() != Some(false) && y.as_str() != Some("false"));
    let author_email_in_notifications = root_settings
        .get("author_email_in_notifications")
        .is_some_and(|y| y.as_bool() == Some(true) || y.as_str() == Some("true"));
    let default_email_name = root_settings
        .get("outgoing_email_default_name")
        .and_then(|y| y.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            dispatch::outgoing_config_default_name().unwrap_or_else(|| "Instructure Canvas".into())
        });
    let reply_to_enabled = dispatch::reply_to_enabled();
    let avatars_enabled: bool = sqlx::query_scalar::<_, Option<String>>(
        "SELECT value FROM settings WHERE name = 'enable_avatars' LIMIT 1",
    )
    .fetch_optional(pool)
    .await?
    .flatten()
    .is_some_and(|v| v == "true");

    let web_call = super::service_call(env, default_root_id).await?;
    let base_url = mail::base_url(&web_call.ctx);
    let host = base_url
        .strip_prefix("https://")
        .or_else(|| base_url.strip_prefix("http://"))
        .unwrap_or(&base_url)
        .to_owned();

    let category = notif.category.as_deref().unwrap_or("");
    let is_registration = category == "Registration";
    let is_migration = category == "Migration";
    let summarizable = !is_registration && !is_migration;
    let feed = notify_store::FEED_TYPES.contains(&notif.name.as_str())
        && !matches!(category, "Summaries" | "Alert");
    let limit = canvas_db::settings::get(pool, "max_messages_per_day_per_user")
        .await?
        .map_or(500i64, |v| v.parse::<i64>().unwrap_or(500));

    let data_course_ids: Vec<i64> = {
        let mut cs = data.i64s("course_ids");
        if cs.is_empty() {
            if let Some(c) = data.i64("course_id") {
                cs.push(c);
            }
        }
        cs
    };
    let data_account_id = data.i64("root_account_id");
    let slug = notification_slug(&notif.name);

    // Group keys by User vs CommunicationChannel and slice in 100s (`iterate_to_list`)
    let mut user_ids: Vec<i64> = Vec::new();
    let mut channel_ids: Vec<i64> = Vec::new();
    for k in recipient_keys {
        match k {
            RecipientKey::User(id) => {
                if !user_ids.contains(id) {
                    user_ids.push(*id);
                }
            }
            RecipientKey::Channel(id) => {
                if !channel_ids.contains(id) {
                    channel_ids.push(*id);
                }
            }
        }
    }

    let mut slices: Vec<Vec<(i64, Option<Vec<i64>>)>> = Vec::new();
    for chunk in user_ids.chunks(100) {
        let list = chunk
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let loaded: Vec<i64> = sqlx::query_scalar(&format!(
            "SELECT id FROM users WHERE id IN ({list})"
        ))
        .fetch_all(pool)
        .await?;
        if !loaded.is_empty() {
            slices.push(loaded.into_iter().map(|u| (u, None)).collect());
        }
    }
    for chunk in channel_ids.chunks(100) {
        let list = chunk
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let loaded: Vec<(i64, i64)> = sqlx::query_as(&format!(
            "SELECT id, user_id FROM communication_channels WHERE id IN ({list})"
        ))
        .fetch_all(pool)
        .await?;
        let mut by_user: Vec<(i64, Vec<i64>)> = Vec::new();
        for (cid, uid) in loaded {
            if let Some(entry) = by_user.iter_mut().find(|(u, _)| *u == uid) {
                if !entry.1.contains(&cid) {
                    entry.1.push(cid);
                }
            } else {
                by_user.push((uid, vec![cid]));
            }
        }
        if !by_user.is_empty() {
            slices.push(
                by_user
                    .into_iter()
                    .map(|(u, cids)| (u, Some(cids)))
                    .collect(),
            );
        }
    }

    for slice in slices {
        let mut immediate_ids: Vec<i64> = Vec::new();
        let dispatch_at = notif
            .delay_for
            .map(|d| now + Duration::seconds(d as i64))
            .unwrap_or(now);

        for (uid, direct_channels) in slice {
            let Some((recipient, user_roots)) = load_user_recipient(pool, uid).await? else {
                continue;
            };

            let all_channels: Vec<ChannelRow> = sqlx::query_as::<
                _,
                (i64, i64, String, String, String, i32, Option<Vec<i64>>),
            >(
                "SELECT id, user_id, path, path_type, workflow_state, bounce_count, root_account_ids
                   FROM communication_channels
                  WHERE user_id = $1 AND workflow_state <> 'retired'
                  ORDER BY position, id",
            )
            .bind(uid)
            .fetch_all(pool)
            .await
            ?
            .into_iter()
            .map(|r| ChannelRow {
                id: r.0,
                user_id: r.1,
                path: r.2,
                path_type: r.3,
                workflow_state: r.4,
                bounce_count: r.5,
                root_account_ids: r.6,
            })
            .collect();

            let default_email_id = all_channels
                .iter()
                .find(|c| c.path_type == "email")
                .map(|c| c.id);

            let channels: Vec<&ChannelRow> = match direct_channels {
                Some(ref direct_ids) => all_channels
                    .iter()
                    .filter(|c| direct_ids.contains(&c.id))
                    .collect(),
                None => all_channels
                    .iter()
                    .filter(|c| {
                        c.path_type != "sms"
                            && (c.workflow_state == "active"
                                || (is_registration && Some(c.id) == default_email_id))
                    })
                    .collect(),
            };

            let do_dashboard = feed && recipient.workflow_state != "pre_registered";
            if channels.is_empty() && !do_dashboard {
                continue;
            }

            let course_nickname = if let Some(cid) = asset_ctx.course_id {
                canvas_db::courses_rows::course_nickname_for_user(pool, uid, cid)
                    .await
                    ?
            } else {
                None
            };

            let tz_name = recipient
                .time_zone
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(root_tz.as_deref().filter(|s| !s.is_empty()))
                .unwrap_or("UTC");
            let tz = CalTz::try_resolve(tz_name).unwrap_or_else(CalTz::utc);
            let locale = recipient
                .locale
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(root_locale.as_deref().filter(|s| !s.is_empty()))
                .unwrap_or("en")
                .to_owned();

            let rctx = RenderCtx {
                pool,
                call: &web_call,
                notification: notif,
                asset_class,
                asset_id,
                user: &recipient,
                data,
                base_url: base_url.clone(),
                host: host.clone(),
                locale,
                tz,
                now,
                root_account_id: default_root_id,
                custom_logo: custom_logo.clone(),
                reply_to_enabled,
                allow_scores_in_emails,
                course_nickname: course_nickname.clone(),
                author_email_in_notifications,
                avatars_enabled,
            };

            let (from_name, reply_to_name) = infer_names(
                pool,
                notif,
                asset_class,
                asset_id,
                uid,
                &asset_ctx,
                course_nickname.as_deref(),
                &default_email_name,
            )
            .await?;

            let defaults_disabled = recipient
                .preferences
                .as_deref()
                .is_some_and(|p| p.lines().any(|l| l.trim() == ":default_notifications_disabled: true"));

            let disabled_for_courses = summarizable
                && !data_course_ids.is_empty()
                && sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS (
                        SELECT 1 FROM notification_policy_overrides o
                        JOIN communication_channels c ON c.id = o.communication_channel_id
                        WHERE c.user_id = $1 AND c.workflow_state <> 'retired'
                          AND o.context_type = 'Course' AND o.context_id = ANY($2)
                          AND o.notification_id IS NULL AND o.workflow_state = 'disabled')",
                )
                .bind(uid)
                .bind(&data_course_ids)
                .fetch_one(pool)
                .await
                ?;

            let mut user_has_policy: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                    SELECT 1 FROM notification_policies p
                    JOIN communication_channels c ON c.id = p.communication_channel_id
                    WHERE c.user_id = $1 AND p.notification_id = $2)",
            )
            .bind(uid)
            .bind(notif.id)
            .fetch_one(pool)
            .await
            ?;

            let recent_count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM messages WHERE user_id = $1 AND to_email = true
                  AND created_at > $2 - interval '24 hours'",
            )
            .bind(uid)
            .bind(now)
            .fetch_one(pool)
            .await
            ?;

            let mut newly_created_policies: HashMap<i64, (i64, String)> = HashMap::new();
            let mut seen_channels: HashSet<i64> = HashSet::new();

            for ch in channels {
                if !seen_channels.insert(ch.id) {
                    continue;
                }
                if ch.root_account_ids != user_roots {
                    sqlx::query(
                        "UPDATE communication_channels SET root_account_ids = $1, updated_at = $2
                          WHERE id = $3 AND root_account_ids IS DISTINCT FROM $1",
                    )
                    .bind(&user_roots)
                    .bind(now)
                    .bind(ch.id)
                    .execute(pool)
                    .await
                    ?;
                }
                if disabled_for_courses {
                    continue;
                }

                let registered =
                    recipient.workflow_state != "pre_registered" && ch.workflow_state != "unconfirmed";

                let (freq, policy_id, override_id): (String, Option<i64>, Option<i64>) = if is_registration {
                    ("immediately".into(), None, None)
                } else if !registered {
                    continue;
                } else if is_migration {
                    ("immediately".into(), None, None)
                } else {
                    let ov: Option<(i64, Option<String>)> = if !data_course_ids.is_empty() || data_account_id.is_some() {
                        sqlx::query_as(
                            "SELECT id, frequency FROM (
                                SELECT id, frequency, CASE WHEN context_type = 'Course' THEN 0 ELSE 1 END AS prio
                                  FROM notification_policy_overrides
                                 WHERE communication_channel_id = $1 AND notification_id = $2
                                   AND ((context_type = 'Course' AND context_id = ANY($3))
                                     OR (context_type = 'Account' AND context_id = $4))
                             ) t ORDER BY prio, id LIMIT 1",
                        )
                        .bind(ch.id)
                        .bind(notif.id)
                        .bind(&data_course_ids)
                        .bind(data_account_id)
                        .fetch_optional(pool)
                        .await
                        ?
                    } else {
                        None
                    };
                    if let Some((oid, f)) = ov {
                        (f.unwrap_or_else(|| "never".into()), None, Some(oid))
                    } else if let Some((pid, f)) = newly_created_policies.get(&ch.id) {
                        (f.clone(), Some(*pid), None)
                    } else {
                        let existing: Option<(i64, Option<String>)> = sqlx::query_as(
                            "SELECT id, frequency FROM notification_policies
                              WHERE communication_channel_id = $1 AND notification_id = $2
                              ORDER BY id LIMIT 1",
                        )
                        .bind(ch.id)
                        .bind(notif.id)
                        .fetch_optional(pool)
                        .await
                        ?;
                        match existing {
                            Some((pid, f)) => (f.unwrap_or_else(|| "never".into()), Some(pid), None),
                            None if Some(ch.id) == default_email_id && !user_has_policy => {
                                let df = if defaults_disabled {
                                    "never"
                                } else {
                                    notify_store::default_frequency(category)
                                };
                                let pid: i64 = sqlx::query_scalar(
                                    "INSERT INTO notification_policies
                                        (notification_id, communication_channel_id, frequency, created_at, updated_at)
                                     VALUES ($1, $2, $3, $4, $4) RETURNING id",
                                )
                                .bind(notif.id)
                                .bind(ch.id)
                                .bind(df)
                                .bind(now)
                                .fetch_one(pool)
                                .await
                                ?;
                                user_has_policy = true;
                                newly_created_policies.insert(ch.id, (pid, df.to_owned()));
                                (df.to_owned(), Some(pid), None)
                            }
                            None => continue,
                        }
                    }
                };

                let is_email = ch.path_type == "email";
                let bouncing = ch.bounce_count >= 1;

                if freq == "immediately" && (is_registration || registered) {
                    let limited = summarizable
                        && (is_email || ch.path_type == "sms")
                        && recent_count >= limit;
                    if !limited {
                        let pk = match ch.path_type.as_str() {
                            "sms" => PathKind::Sms,
                            "slack" => PathKind::Slack,
                            "push" => PathKind::Push,
                            _ => PathKind::Email,
                        };
                        let parts = render_template(
                            &slug,
                            pk,
                            &rctx,
                            notif_row.subject.as_deref(),
                        )
                        .await?;
                        if parts.transmission_errors.is_some() {
                            // Rails raises inside Message#populate_body when a deprecated
                            // template file is absent; DelayedNotification#process catches
                            // it without creating a Message or failing the Delayed::Job.
                            continue;
                        }
                        let body = truncate_invalid(if pk == PathKind::Push {
                            parts
                                .body
                                .rsplit_once("\n\n\n\n\n\n________________________________________\n\n")
                                .map_or(parts.body.clone(), |(b, _)| b.to_owned())
                        } else {
                            parts.body
                        });
                        let html_body = if is_email && !parts.html_body.is_empty() {
                            Some(truncate_invalid(parts.html_body))
                        } else {
                            None
                        };
                        let wf_state = if recipient.workflow_state == "deleted" {
                            "closed"
                        } else if bouncing {
                            "bounced"
                        } else {
                            "staged"
                        };
                        let msg_id = insert_message_row(
                            pool,
                            notif,
                            ch,
                            asset_class,
                            asset_id,
                            asset_ctx.root_account_id,
                            &parts.subject,
                            &body,
                            html_body.as_deref(),
                            parts.url.as_deref(),
                            from_name.as_deref(),
                            reply_to_name.as_deref(),
                            parts.transmission_errors.as_deref(),
                            wf_state,
                            if wf_state == "staged" {
                                Some(dispatch_at)
                            } else {
                                None
                            },
                            now,
                        )
                        .await?;
                        if wf_state == "staged" {
                            immediate_ids.push(msg_id);
                        }
                    }

                    if summarizable && is_email && (limited || bouncing) {
                        let fb_pid: i64 = match sqlx::query_scalar::<_, i64>(
                            "SELECT id FROM notification_policies
                              WHERE communication_channel_id = $1 AND notification_id IS NULL
                                AND frequency = 'daily' ORDER BY id LIMIT 1",
                        )
                        .bind(ch.id)
                        .fetch_optional(pool)
                        .await
                        ?
                        {
                            Some(id) => id,
                            None => sqlx::query_scalar(
                                "INSERT INTO notification_policies
                                    (communication_channel_id, frequency, created_at, updated_at)
                                 VALUES ($1, 'daily', $2, $2) RETURNING id",
                            )
                            .bind(ch.id)
                            .bind(now)
                            .fetch_one(pool)
                            .await
                            ?,
                        };
                        let parts = render_template(
                            &slug,
                            PathKind::Summary,
                            &rctx,
                            notif_row.subject.as_deref(),
                        )
                        .await?;
                        insert_delayed_message(
                            pool,
                            notif.id,
                            Some(fb_pid),
                            None,
                            uid,
                            ch.id,
                            "daily",
                            asset_class,
                            asset_id,
                            asset_ctx.root_account_id,
                            &parts,
                            recipient.time_zone.clone(),
                            shard_id.unwrap_or(0),
                            now,
                        )
                        .await?;
                    }
                } else if is_email && (freq == "daily" || freq == "weekly") {
                    let parts = render_template(
                        &slug,
                        PathKind::Summary,
                        &rctx,
                        notif_row.subject.as_deref(),
                    )
                    .await?;
                    insert_delayed_message(
                        pool,
                        notif.id,
                        policy_id,
                        override_id,
                        uid,
                        ch.id,
                        &freq,
                        asset_class,
                        asset_id,
                        asset_ctx.root_account_id,
                        &parts,
                        recipient.time_zone.clone(),
                        shard_id.unwrap_or(0),
                        now,
                    )
                    .await?;
                }
            }

            if do_dashboard {
                let parts = render_template(
                    &slug,
                    PathKind::Summary,
                    &rctx,
                    notif_row.subject.as_deref(),
                )
                .await?;
                insert_dashboard_stream_item(
                    pool,
                    notif,
                    asset_class,
                    asset_id,
                    asset_ctx.root_account_id,
                    &recipient,
                    &parts,
                    from_name.as_deref(),
                    reply_to_name.as_deref(),
                    &asset_ctx,
                    now,
                )
                .await?;
            }
        }

        if !immediate_ids.is_empty() {
            enqueue_dispatch_for_shard(env, shard_id, &immediate_ids, dispatch_at, now).await?;
        }
    }

    Ok(())
}

fn sti_base_class(asset_class: &str) -> &str {
    match asset_class {
        "Announcement" => "DiscussionTopic",
        "SubAssignment" => "Assignment",
        "StudentEnrollment"
        | "TeacherEnrollment"
        | "TaEnrollment"
        | "DesignerEnrollment"
        | "ObserverEnrollment" => "Enrollment",
        other => other,
    }
}

#[allow(clippy::too_many_arguments)]
async fn insert_message_row(
    pool: &PgPool,
    notif: &Notification,
    ch: &ChannelRow,
    asset_class: &str,
    asset_id: i64,
    root_account_id: Option<i64>,
    subject: &str,
    body: &str,
    html_body: Option<&str>,
    url: Option<&str>,
    from_name: Option<&str>,
    reply_to_name: Option<&str>,
    transmission_errors: Option<&str>,
    workflow_state: &str,
    dispatch_at: Option<NaiveDateTime>,
    now: NaiveDateTime,
) -> Result<i64, JobError> {
    let iso = now.date().iso_week();
    let table = format!("messages_{}_{:02}", iso.year(), iso.week());
    let to_email = matches!(ch.path_type.as_str(), "email" | "sms");
    let id: i64 = sqlx::query_scalar(&format!(
        "INSERT INTO {table} (id, \"to\", subject, delay_for, dispatch_at, workflow_state,
            notification_id, communication_channel_id, context_id, context_type, user_id,
            created_at, updated_at, notification_name, url, path_type, from_name, to_email,
            root_account_id, body, html_body, reply_to_name, transmission_errors)
         VALUES (nextval('messages_id_seq'), $1, $2, $3, $4, $5, $6, $7, $8, $9, $10,
            $11, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21)
         RETURNING id"
    ))
    .bind(&ch.path)
    .bind(subject)
    .bind(notif.delay_for.unwrap_or(120))
    .bind(dispatch_at)
    .bind(workflow_state)
    .bind(notif.id)
    .bind(ch.id)
    .bind(asset_id)
    .bind(sti_base_class(asset_class))
    .bind(ch.user_id)
    .bind(now)
    .bind(&notif.name)
    .bind(url)
    .bind(&ch.path_type)
    .bind(from_name)
    .bind(to_email.then_some(true))
    .bind(root_account_id)
    .bind(body)
    .bind(html_body)
    .bind(reply_to_name)
    .bind(transmission_errors)
    .fetch_one(pool)
    .await?;
    Ok(id)
}

#[allow(clippy::too_many_arguments)]
async fn insert_delayed_message(
    pool: &PgPool,
    notification_id: i64,
    policy_id: Option<i64>,
    override_id: Option<i64>,
    user_id: i64,
    channel_id: i64,
    frequency: &str,
    asset_class: &str,
    asset_id: i64,
    root_account_id: Option<i64>,
    parts: &RenderedParts,
    time_zone: Option<String>,
    shard_id: i64,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    let pseudonym_account_id: Option<i64> = sqlx::query_scalar(
        "SELECT account_id FROM pseudonyms WHERE user_id = $1 AND workflow_state <> 'deleted' ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let freq_static: &'static str = if frequency == "weekly" { "weekly" } else { "daily" };
    let summary = notify_store::Summary {
        user_id,
        channel_id,
        frequency: freq_static,
        policy: notify_store::PolicyRef::DailyLimit,
        time_zone,
        pseudonym_account_id,
    };
    let send_at = mail::summary_send_at(&summary, shard_id, now).map_err(job_error)?;
    sqlx::query(
        "INSERT INTO delayed_messages (notification_id, notification_policy_id, context_id, context_type,
            communication_channel_id, frequency, workflow_state, created_at, updated_at, send_at,
            link, name_of_topic, summary, root_account_id, notification_policy_override_id)
         VALUES ($1, $2, $3, $4, $5, $6, 'pending', $7, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(notification_id)
    .bind(policy_id)
    .bind(asset_id)
    .bind(sti_base_class(asset_class))
    .bind(channel_id)
    .bind(frequency)
    .bind(now)
    .bind(send_at)
    .bind(&parts.url)
    .bind(&parts.subject)
    .bind(&parts.body)
    .bind(root_account_id)
    .bind(override_id)
    .execute(pool)
    .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn insert_dashboard_stream_item(
    pool: &PgPool,
    notif: &Notification,
    asset_class: &str,
    asset_id: i64,
    root_account_id: Option<i64>,
    recipient: &Recipient,
    parts: &RenderedParts,
    from_name: Option<&str>,
    reply_to_name: Option<&str>,
    asset_ctx: &AssetContext,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    let s = |x: &str| Y::Str(x.to_owned());
    let opt = |x: Option<&str>| x.map_or(Y::Nil, s);
    let mut pairs: Vec<(&str, Y)> = vec![
        ("id", Y::Nil),
        ("to", s("dashboard")),
        ("from", Y::Nil),
        ("subject", s(&parts.subject)),
        ("body", s(&parts.body)),
        ("delay_for", Y::Int(notif.delay_for.unwrap_or(120) as i64)),
        ("dispatch_at", Y::Nil),
        ("sent_at", Y::Nil),
        ("workflow_state", Y::Nil),
        ("transmission_errors", Y::Nil),
        ("is_bounced", Y::Nil),
        ("notification_id", Y::Int(notif.id)),
        ("communication_channel_id", Y::Nil),
        ("context_id", Y::Int(asset_id)),
        ("context_type", s(sti_base_class(asset_class))),
        ("user_id", Y::Int(recipient.id)),
        ("created_at", Y::Nil),
        ("updated_at", Y::Nil),
        ("notification_name", s(&notif.name)),
        ("url", opt(parts.url.as_deref())),
        ("path_type", s("summary")),
        ("from_name", opt(from_name)),
        ("to_email", Y::Nil),
        ("html_body", s(&parts.html_body)),
        ("root_account_id", root_account_id.map_or(Y::Nil, Y::Int)),
        ("reply_to_name", opt(reply_to_name)),
        (
            "notification_category",
            notif
                .category
                .as_deref()
                .map_or(Y::Nil, |c| s(notify_store::display_category(c))),
        ),
        (
            "context_short_name",
            opt(asset_ctx.context_short_name.as_deref()),
        ),
        ("type", s("Message")),
        ("user_short_name", s(&recipient.short_name)),
    ];
    if !asset_ctx.asset_has_context || asset_ctx.context_short_name.is_none() {
        pairs.retain(|(k, _)| *k != "context_short_name");
    }
    let data = canvas_core::yaml::encode(&Y::Hash(
        pairs.into_iter().map(|(k, v)| (s(k), v)).collect(),
    ));
    let stream_has_ctx = asset_ctx.asset_has_context && asset_class != "Course";
    let stream_ctx_type = stream_has_ctx
        .then_some(asset_ctx.context_type.as_deref())
        .flatten();
    let stream_ctx_id = stream_has_ctx.then_some(asset_ctx.context_id).flatten();
    let category = notif.category.as_deref().map(notify_store::display_category);
    let si_id: i64 = sqlx::query_scalar(
        "INSERT INTO stream_items (data, created_at, updated_at, context_type, context_id,
            asset_type, asset_id, notification_category)
         VALUES ($1, $2, $2, $3, $4, 'Message', NULL, $5) RETURNING id",
    )
    .bind(&data)
    .bind(now)
    .bind(stream_ctx_type)
    .bind(stream_ctx_id)
    .bind(category)
    .fetch_one(pool)
    .await?;
    sqlx::query(
        "INSERT INTO stream_item_instances (stream_item_id, user_id, hidden, workflow_state, context_type, context_id)
         VALUES ($1, $2, false, NULL, $3, $4)",
    )
    .bind(si_id)
    .bind(recipient.id)
    .bind(stream_ctx_type)
    .bind(stream_ctx_id)
    .execute(pool)
    .await?;
    sqlx::query("UPDATE users SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(recipient.id)
        .execute(pool)
        .await?;
    Ok(())
}

pub(super) async fn enqueue_dispatch_for_shard(
    env: &Env<'_>,
    shard_id: Option<i64>,
    ids: &[i64],
    dispatch_at: NaiveDateTime,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    let login = env.login_pool();
    let default_shard = canvas_db::shards::default_shard_id(&login)
        .await?;
    let target_shard = shard_id.unwrap_or(default_shard);
    // For single DeliverWorker on another shard, Switchman serializes the local id
    // (or global id when crossing shards). With job shard_id = target_shard, the worker
    // activates target_shard first so local ids resolve directly.
    let (tag, handler) = match ids {
        [] => return Ok(()),
        [id] => {
            let gid = if target_shard > 0 && target_shard != default_shard && *id < IDS_PER_SHARD {
                target_shard * IDS_PER_SHARD + *id
            } else {
                *id
            };
            (
                "MessageDispatcher::DeliverWorker#perform",
                format!(
                    "--- !ruby/struct:MessageDispatcher::DeliverWorker\nmessage: !ruby/ActiveRecord:Message {gid}\n"
                ),
            )
        }
        many => {
            let t = now.format("%Y-%m-%d %H:%M:%S.%9f Z");
            let mut h = String::from(
                "--- !ruby/struct:MessageDispatcher\nobject: !ruby/class 'MessageDispatcher'\nmethod: :deliver_batch\nargs:\n",
            );
            let first_zone = "&1 !ruby/object:ActiveSupport::TimeZone\n        name: Etc/UTC";
            for (i, id) in many.iter().enumerate() {
                let zone = if i == 0 { first_zone } else { "*1" };
                h.push_str(&format!(
                    "{lead} !ruby/object:Message::Queued\n    id: {id}\n    created_at: !ruby/object:ActiveSupport::TimeWithZone\n      utc: {t}\n      zone: {zone}\n      time: {t}\n",
                    lead = if i == 0 { "- -" } else { "  -" }
                ));
            }
            h.push_str("kwargs: {}\nfail_cb: \npermanent_fail_cb: \nsender: \nsender_is_object: true\nsender_is_class: false\n");
            ("MessageDispatcher.deliver_batch", h)
        }
    };
    let mut tx = canvas_db::shards::job_transaction(&login).await?;
    sqlx::query(
        "INSERT INTO delayed_jobs (priority, attempts, handler, queue, run_at, created_at, updated_at, tag, max_attempts, shard_id)
         VALUES (25, 0, $1, 'canvas_queue', $2, $3, $3, $4, 15, $5)",
    )
    .bind(handler)
    .bind(dispatch_at)
    .bind(now)
    .bind(tag)
    .bind(target_shard)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
