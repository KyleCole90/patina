//! Attachments::Verification and User#allow_avatar_access?. The user
//! named by a link can differ from the one making the HTTP request.

use canvas_core::id::{GlobalId, IDS_PER_SHARD};
use canvas_db::files_store::{self as fdb, AttachmentRow};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{self, CourseworkScope, TopicContext};
use canvas_policy::files_facts::{FileContext, FilesScope, load_files};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Value, json};

use super::FilePerm;
use crate::api::Fallback;
use crate::page::services_jwt;
use crate::session_sync::global_base;

pub(super) async fn issue(
    perm: &FilePerm<'_>,
    id: i64,
    user: Option<i64>,
) -> Result<String, Fallback> {
    let base = global_base(perm.env.pool).await?;
    let mut body = json!({"id": base + id, "ctx": null});
    if let Some(uid) = user {
        body["user_id"] = json!(base + uid);
    }
    body["exp"] = json!(perm.now.and_utc().timestamp() + 3600);
    Ok(services_jwt::sign_hs256_jws(
        &body,
        crate::security_yml::jwt_encryption_key()?.as_bytes(),
    ))
}

fn local_id(id: GlobalId, base: i64) -> Option<i64> {
    (id.shard() == 0 || id.shard() == base / IDS_PER_SHARD).then(|| id.local())
}

pub(super) async fn grants(
    perm: &mut FilePerm<'_>,
    att: &AttachmentRow,
    token: &str,
    right: &str,
) -> Result<bool, Fallback> {
    let keys: Vec<_> = crate::security_yml::jwt_encryption_keys_or_none()
        .iter()
        .map(|k| Some(k.as_bytes()))
        .collect();
    let Ok(body) =
        services_jwt::decode_jwt(token.as_bytes(), &keys, perm.now.and_utc().timestamp())
    else {
        return Ok(false);
    };
    let pool = perm.env.pool;
    let base = global_base(pool).await?;
    if body.get("id").and_then(Value::as_i64) != Some(base + att.id) {
        return Ok(false);
    }
    let map = body.get("pm").filter(|v| !v.is_null());
    let user = match body.get("user_id") {
        None | Some(Value::Null) if map.is_none() => return Ok(true),
        None | Some(Value::Null) => None,
        Some(id) => {
            let Some(uid) = id.as_i64().and_then(|n| local_id(GlobalId(n), base)) else {
                return Ok(false);
            };
            if !canvas_db::submissions_rows::user_exists(pool, uid).await? {
                return Err(Fallback::not_found_at(Default::default()));
            }
            Some(UserId(uid))
        }
    };
    if let (Some(map), Some(ctx)) = (map, body.get("ctx").and_then(Value::as_str)) {
        if map != "r_rd" || !matches!(right, "read" | "download") {
            return Ok(false);
        }
        let Some((kind, raw)) = ctx.rsplit_once('_') else {
            return Ok(false);
        };
        let Some(id) = GlobalId::parse(raw).and_then(|n| local_id(n, base)) else {
            return Ok(false);
        };
        // Context.find_asset_by_asset_string only resolves Context::ASSET_TYPES.
        // A course, group, user or account is not an asset in that table.
        return match kind {
            "assignment" | "submission" | "discussion_entry" | "discussion_topic" => {
                context_right(perm, kind, id, user, "read").await
            }
            "attachment" => file_rights(perm, id, user, &["read"]).await,
            "assessment_question" => super::quiz_access::question(perm, id, user, false).await,
            "quiz" => super::quiz_access::grants(perm, id, user, None, "read").await,
            "quiz_submission" => super::quiz_access::attempt(perm, att, id, user, false).await,
            _ => Ok(false),
        };
    }
    file_rights(perm, att.id, user, &[right]).await
}

pub(super) async fn context_right(
    perm: &mut FilePerm<'_>,
    kind: &str,
    id: i64,
    user: Option<UserId>,
    right: &str,
) -> Result<bool, Fallback> {
    let mut scope = scope_for_user(perm, user);
    let mut cw = CourseworkScope::default();
    let context = match kind {
        "course" => FileContext::Course(CourseId(id)),
        "group" => FileContext::Group(id),
        "user" => FileContext::User(UserId(id)),
        "account" => FileContext::Account(AccountId(id)),
        "assignment" => FileContext::Assignment(id),
        "submission" => FileContext::Submission(id),
        "discussion_topic" | "discussion_entry" => FileContext::Other,
        _ => return Ok(false),
    };
    match context {
        FileContext::Course(id) => scope.courses.push(id),
        FileContext::Group(id) => scope.groups.push(id),
        FileContext::User(id) => scope.users.push(id),
        FileContext::Account(id) => scope.accounts.push(id),
        FileContext::Assignment(id) => cw.assignments.push(id),
        FileContext::Submission(id) => cw.submissions.push(id),
        FileContext::Other if kind == "discussion_topic" => cw.discussion_topics.push(id),
        FileContext::Other => cw.discussion_entries.push(id),
    }
    let mut probe = canvas_policy::facts::Facts::default();
    if matches!(
        context,
        FileContext::Assignment(_) | FileContext::Submission(_) | FileContext::Other
    ) {
        coursework_facts::load(perm.env.pool, &mut probe, &cw).await?;
        scope
            .courses
            .extend(probe.coursework.assignments.values().map(|a| a.course_id));
        scope
            .users
            .extend(probe.coursework.submissions.values().map(|s| s.user_id));
        for topic in probe.coursework.discussion_topics.values() {
            match topic.context {
                TopicContext::Course(cid) => scope.courses.push(cid),
                TopicContext::Group(gid) => scope.groups.push(gid),
                TopicContext::Other => {}
            }
        }
    }
    let mut facts = load_files(perm.env.pool, &scope).await?;
    facts.coursework = probe.coursework;
    perm.flags
        .settle(&perm.env, |features| {
            let p = Policy::new(&facts, features, perm.now);
            match kind {
                "discussion_topic" => facts
                    .coursework
                    .discussion_topics
                    .get(&id)
                    .is_some_and(|t| p.grants(t, user, right)),
                "discussion_entry" => facts
                    .coursework
                    .discussion_entries
                    .get(&id)
                    .is_some_and(|e| p.grants(e, user, right)),
                _ => p.file_context_grants(context, user, right),
            }
        })
        .await
        .map_err(crate::api::raised::db_err)
}

/// AttachmentAssociation.verify_access. A location suppresses the URL
/// verifier even when it names a missing or disabled association.
pub(super) async fn via_location(
    perm: &mut FilePerm<'_>,
    att: &AttachmentRow,
    location: &str,
    user: Option<UserId>,
) -> Result<bool, Fallback> {
    if location.starts_with("avatar_") {
        return avatar(perm, att, location).await;
    }
    let Some((kind, raw)) = location.rsplit_once('_') else {
        return Ok(false);
    };
    let pool = perm.env.pool;
    let base = global_base(pool).await?;
    let Some(id) = GlobalId::parse(raw).and_then(|n| local_id(n, base)) else {
        return Ok(false);
    };
    if perm
        .ask(|p| {
            p.facts
                .files
                .attachments
                .get(&att.id)
                .is_none_or(|a| p.attachment_locked_for(a, user, false).is_some())
        })
        .await?
    {
        return Ok(false);
    }
    let (class, concern) = match kind {
        "course_syllabus" => ("Course", Some("syllabus_body")),
        "course" => ("Course", None),
        "assignment" => ("Assignment", None),
        "submission" => ("Submission", None),
        "discussion_entry" => ("DiscussionEntry", None),
        "discussion_topic" => ("DiscussionTopic", None),
        "terms_of_service_content" => ("TermsOfServiceContent", None),
        "quiz" => ("Quizzes::Quiz", None),
        "quiz_question" => ("Quizzes::QuizQuestion", None),
        "assessment_question" => {
            if att.context_type.as_deref() != Some("AssessmentQuestion")
                || att.context_id != Some(id)
                || user.is_none()
            {
                return Ok(false);
            }
            let Some(root) = att.root_account_id else {
                return Ok(false);
            };
            if !perm
                .ask(|p| p.feature_enabled(AccountId(root), "file_association_access"))
                .await?
            {
                return Ok(false);
            }
            return super::quiz_access::question(perm, id, user, false).await;
        }
        "quiz_submission" => return super::quiz_access::attempt(perm, att, id, user, true).await,
        "account_notification" => ("AccountNotification", None),
        "calendar_event" => ("CalendarEvent", None),
        "conversation_message" => ("ConversationMessage", None),
        "learning_outcome" => ("LearningOutcome", None),
        "learning_outcome_group" => ("LearningOutcomeGroup", None),
        "wiki_page" => ("WikiPage", None),
        _ => return Ok(false),
    };
    let Some(root) = fdb::attachment_association_root(pool, att.id, class, id, concern).await?
    else {
        return Ok(false);
    };
    if class == "Course" {
        let Some(course) = fdb::find_course(pool, id).await? else {
            return Ok(false);
        };
        if !perm
            .ask(|p| {
                p.feature_enabled(
                    AccountId(course.root_account_id),
                    "disable_file_verifiers_in_public_syllabus",
                )
            })
            .await?
        {
            return Ok(false);
        }
        return context_right(perm, "course", id, user, "read_syllabus").await;
    }
    if root == 0 || class == "ConversationMessage" {
        return Err(Fallback("attachment association outside root account"));
    }
    if !perm
        .ask(|p| p.feature_enabled(AccountId(root), "file_association_access"))
        .await?
    {
        return Ok(false);
    }
    if matches!(kind, "quiz" | "quiz_question") {
        if user.is_none() {
            return Ok(false);
        }
        let quiz = if kind == "quiz_question" {
            let Some(qid) = canvas_db::quizzes_store::list_quiz_questions_by_ids(pool, &[id])
                .await?
                .first()
                .and_then(|q| q.quiz_id)
            else {
                return Ok(false);
            };
            qid
        } else {
            id
        };
        return super::quiz_access::grants(perm, quiz, user, None, "read").await;
    }
    match kind {
        "assignment" | "submission" | "discussion_entry" | "discussion_topic" => {
            if user.is_none() {
                return Ok(false);
            }
            context_right(perm, kind, id, user, "read").await
        }
        _ => Err(Fallback("attachment association context access")),
    }
}

fn scope_for_user(perm: &FilePerm<'_>, user: Option<UserId>) -> FilesScope {
    FilesScope {
        users: user.into_iter().collect(),
        accounts: perm
            .env
            .site_admin_id
            .into_iter()
            .chain(perm.env.domain_root_account_id)
            .map(AccountId)
            .collect(),
        ..Default::default()
    }
}

async fn file_rights(
    perm: &mut FilePerm<'_>,
    id: i64,
    user: Option<UserId>,
    rights: &[&str],
) -> Result<bool, Fallback> {
    let mut scope = scope_for_user(perm, user);
    scope.attachments.push(id);
    let mut facts = load_files(perm.env.pool, &scope).await?;
    super::load_assignment_access(perm.env.pool, &mut facts, id, user).await?;
    perm.flags
        .settle(&perm.env, |features| {
            let p = Policy::new(&facts, features, perm.now);
            facts
                .files
                .attachments
                .get(&id)
                .is_some_and(|a| rights.iter().any(|r| p.grants(a, user, r)))
        })
        .await
        .map_err(crate::api::raised::db_err)
}

async fn avatar(
    perm: &mut FilePerm<'_>,
    att: &AttachmentRow,
    location: &str,
) -> Result<bool, Fallback> {
    let pool = perm.env.pool;
    let base = global_base(pool).await?;
    let Some(uid) = location
        .rsplit('_')
        .next()
        .and_then(GlobalId::parse)
        .and_then(|n| local_id(n, base))
    else {
        return Ok(false);
    };
    let Some(user) = canvas_db::users_rows::find_user(pool, uid).await? else {
        return Ok(false);
    };
    if !matches!(
        user.avatar_image_source.as_deref(),
        Some("attachment" | "external")
    ) {
        return Ok(false);
    }
    let Some(url) = user.avatar_image_url else {
        return Ok(false);
    };
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let id = path
        .rsplit_once("/images/thumbnails/")
        .map(|(_, id)| id)
        .or_else(|| {
            path.strip_suffix("/download")?
                .rsplit_once("/files/")
                .map(|(_, id)| id)
        });
    if id.and_then(GlobalId::parse).and_then(|n| local_id(n, base)) != Some(att.id) {
        return Ok(false);
    }
    file_rights(perm, att.id, Some(UserId(uid)), &["read", "download"]).await
}
