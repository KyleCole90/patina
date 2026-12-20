//! GraphQLNodeLoader policies for objects backed by a context association.
use super::{GqlRequest, helpers};
use crate::api::{Fallback, raised::db_err};
use crate::routes::accounts::Perm;
use canvas_db::graphql_rows;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};

pub(super) async fn grading(req: &GqlRequest, kind: &str, id: i64) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some((course, account)) = graphql_rows::grading_context(pool, kind == "GradingPeriod", id)
        .await
        .map_err(db_err)?
    else {
        return Ok(false);
    };
    if let Some(cid) = course {
        if super::ops_reads::course_rights_pair(req, cid, "read", "manage")
            .await?
            .0
        {
            return Ok(true);
        }
    }
    let Some(aid) = account else { return Ok(false) };
    if course.is_none() && helpers::membership_visible(req, "Account", aid).await? {
        return Ok(true);
    }
    canvas_db::audit_rows::account_has_associated_user(pool, aid, req.user_id)
        .await
        .map_err(db_err)
}

pub(super) async fn visible(req: &GqlRequest, kind: &str, id: i64) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(row) = graphql_rows::node_context(pool, kind, id)
        .await
        .map_err(db_err)?
    else {
        return match kind {
            "GroupSet" | "PostPolicy" | "ScheduledPost" | "Progress" => {
                Err(helpers::missing_module())
            }
            "UsageRights" => Err(Fallback::nil_method("context")),
            _ => Ok(false),
        };
    };
    if kind == "CommentBankItem" {
        return Ok(row.owner == Some(req.user_id));
    }
    let me = UserId(req.user_id);
    let viewer = req.viewer_id().map(UserId);
    let mut scope = GroupScope {
        users: vec![me],
        ..Default::default()
    };
    let context = row.kind.as_deref().zip(row.id);
    match context {
        Some(("Course", cid)) => scope.courses.push(CourseId(cid)),
        Some(("Account", aid)) => scope.accounts.push(AccountId(aid)),
        Some(("Group", gid)) => scope.groups.push(gid),
        Some(("User", uid)) => scope.users.push(UserId(uid)),
        None if kind == "LearningOutcome" => (),
        None => return Err(Fallback::nil_method("grants_right?")),
        Some((name, _)) => return Err(helpers::missing_context_type(name)),
    }
    let mut perm = Perm::load(&req.call, &scope).await?;
    let visible = perm.ask(|p| {
        let grants = |right: &str| match context {
            Some(("Course", cid)) => p
                .facts
                .courses
                .get(&CourseId(cid))
                .is_some_and(|c| p.grants(c, viewer, right)),
            Some(("Account", aid)) => p
                .facts
                .accounts
                .get(&AccountId(aid))
                .is_some_and(|a| p.grants(a, viewer, right)),
            Some(("Group", gid)) => p
                .facts
                .group_facts
                .groups
                .get(&gid)
                .is_some_and(|g| p.grants(g, viewer, right)),
            Some(("User", uid)) => p
                .facts
                .users
                .get(&UserId(uid))
                .is_some_and(|u| p.grants(u, viewer, right)),
            _ => false,
        };
        match kind {
            "LearningOutcome" if context.is_none() => p.grants(
                p.account(p.facts.site_admin),
                viewer,
                "read_global_outcomes",
            ),
            "LearningOutcome" => grants("read_outcomes"),
            "GroupSet" => {
                (!row.non_collaborative
                    || [
                        "manage_tags_add",
                        "manage_tags_manage",
                        "manage_tags_delete",
                    ]
                    .into_iter()
                    .any(grants))
                    && grants("read")
            }
            "AssignmentGroup" => [
                "read",
                "view_all_grades",
                "manage_grades",
                "manage_assignments_add",
                "manage_assignments_edit",
            ]
            .into_iter()
            .any(grants),
            "ModuleProgression" => {
                // The loader reads current_user.id only after the course read check.
                grants("read") && (viewer.is_none() || row.owner == Some(req.user_id) || grants("view_all_grades"))
            }
            "PostPolicy" | "ScheduledPost" => grants("manage_grades"),
            "CustomGradeStatus" | "StandardGradeStatus" => grants("manage"),
            _ => grants("read"),
        }
    })
    .await?;
    if kind == "ModuleProgression" && visible && viewer.is_none() {
        return Err(Fallback::nil_method("id"));
    }
    Ok(visible)
}

pub(super) async fn page(req: &GqlRequest, id: i64) -> Result<bool, Fallback> {
    page_grants(req,id,"read").await
}

pub(super) async fn page_grants(req: &GqlRequest, id: i64, right: &'static str) -> Result<bool, Fallback> {
    use canvas_policy::wiki_page::{WikiScope, load_wiki};
    let me = UserId(req.user_id);
    let mut perm = Perm::load(&req.call, &GroupScope::default()).await?;
    let scope = WikiScope {
        users: vec![me],
        accounts: vec![
            perm.facts.site_admin,
            AccountId(req.call.ctx.domain_root_account.id),
        ],
        wiki_pages: vec![id],
        ..Default::default()
    };
    perm.facts = load_wiki(req.call.ctx.app.db.default_pool(), &scope)
        .await
        .map_err(db_err)?;
    perm.ask(|p| {
        p.facts
            .wiki
            .wiki_pages
            .get(&id)
            .map(|page| p.grants(page, req.viewer_id().map(UserId), right))
    })
    .await?
    .ok_or_else(helpers::missing_module)
}

pub(super) async fn rubric(req: &GqlRequest, id: i64) -> Result<bool, Fallback> {
    use canvas_policy::outcomes_rubrics_facts::{self, OutcomesRubricsScope};
    let pool = req.call.ctx.app.db.default_pool();
    let Some(row) = canvas_db::graphql_wave6::find_rubric_for_archive(pool, id)
        .await
        .map_err(db_err)?
    else {
        return Ok(false);
    };
    let me = UserId(req.user_id);
    let mut scope = GroupScope {
        users: vec![me],
        ..Default::default()
    };
    match row.context_type.as_str() {
        "Course" => scope.courses.push(CourseId(row.context_id)),
        "Account" => scope.accounts.push(AccountId(row.context_id)),
        "Group" => scope.groups.push(row.context_id),
        _ => (),
    }
    let mut perm = Perm::load(&req.call, &scope).await?;
    let rubrics = OutcomesRubricsScope {
        rubrics: vec![id],
        ..Default::default()
    };
    outcomes_rubrics_facts::load(pool, &mut perm.facts, &rubrics)
        .await
        .map_err(db_err)?;
    perm.ask(|p| {
        p.facts
            .outcomes_rubrics
            .rubrics
            .get(&id)
            .is_some_and(|r| p.grants(r, req.viewer_id().map(UserId), "read"))
    })
    .await
}

pub(super) async fn entry(req: &GqlRequest, id: i64) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(entry) = canvas_db::graphql_discussions::find_entry(pool, id)
        .await
        .map_err(db_err)?
    else {
        return Ok(false);
    };
    let Some((mut perm, _)) = entry_policy(req, &entry).await? else {
        return Ok(false);
    };
    perm.ask(|p| {
        p.facts
            .coursework
            .discussion_entries
            .get(&id)
            .is_some_and(|e| p.grants(e, req.viewer_id().map(UserId), "read"))
    })
    .await
}

pub(super) async fn entry_permissions(
    req: &GqlRequest,
    entry: &canvas_db::graphql_discussions::DiscussionEntryFullRow,
) -> Result<serde_json::Value, Fallback> {
    let Some((mut perm, topic)) = entry_policy(req, entry).await? else {
        return Ok(serde_json::Value::Null);
    };
    let threaded =
        super::ops_discussions::threaded(req.call.ctx.app.db.default_pool(), &topic).await?;
    perm.ask(|p| {
        let fact = p.facts.coursework.discussion_entries.get(&entry.id);
        super::ops_discussions::entry_permissions(
            |right| fact.is_some_and(|e| p.grants(e, req.viewer_id().map(UserId), right)),
            entry.deleted(),
            threaded,
            topic.allow_rating,
            true,
        )
    })
    .await
}

async fn entry_policy<'a>(
    req: &'a GqlRequest,
    entry: &canvas_db::graphql_discussions::DiscussionEntryFullRow,
) -> Result<
    Option<(
        crate::routes::discussions::DiscPerm<'a>,
        canvas_db::graphql_discussions::DiscussionTopicFullRow,
    )>,
    Fallback,
> {
    use canvas_policy::coursework_facts::CourseworkScope;
    let Some(tid) = entry.discussion_topic_id else {
        return Ok(None);
    };
    let id = entry.id;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(topic) = canvas_db::graphql_discussions::find_topic(pool, tid)
        .await
        .map_err(db_err)?
    else {
        return Ok(None);
    };
    let ctx = super::ops_discussions::resolve_topic_context(pool, &topic).await?;
    let me = UserId(req.user_id);
    let scope = GroupScope {
        users: vec![me],
        courses: ctx.course.iter().map(|c| CourseId(c.id)).collect(),
        groups: ctx.group.iter().map(|g| g.id).collect(),
        accounts: vec![AccountId(ctx.root_account_id)],
        ..Default::default()
    };
    let cw = CourseworkScope {
        discussion_topics: vec![tid],
        discussion_entries: vec![id],
        ..Default::default()
    };
    let mut perm =
        crate::routes::discussions::DiscPerm::load(&req.call, &scope, &cw, &Default::default())
            .await?;
    ctx.resolve_group_parent(&mut perm.facts);
    Ok(Some((perm, topic)))
}

pub(super) async fn quiz(
    req: &GqlRequest,
    id: i64,
    visibility_only: bool,
) -> Result<bool, Fallback> {
    use crate::routes::quizzes::common as policy;
    use canvas_db::quizzes_store as quizzes;
    let pool = req.call.ctx.app.db.default_pool();
    let Some(quiz) = quizzes::find_quiz_by_id(pool, id).await.map_err(db_err)? else {
        return Ok(false);
    };
    if quiz.context_type != "Course" {
        return Ok(false);
    }
    let Some(course) = canvas_db::serializer_rows::courses(pool, &[quiz.context_id])
        .await
        .map_err(db_err)?
        .pop()
    else {
        return Ok(false);
    };
    let me = Some(req.user_id);
    let mut perm = policy::load_course_perm(&req.call, course.id, &[]).await?;
    let mut cp = policy::eval_course_perms(&mut perm, &course, me).await?;
    policy::load_observer_context(pool, course.id, me, &mut cp).await?;
    let overrides =
        quizzes::active_overrides_for_quizzes(pool, &[id], quiz.assignment_id.as_slice())
            .await
            .map_err(db_err)?;
    let ids: Vec<_> = overrides.iter().map(|o| o.id).collect();
    let students = quizzes::override_student_ids(pool, &ids)
        .await
        .map_err(db_err)?;
    let sections = quizzes::user_student_section_ids(pool, course.id, req.user_id)
        .await
        .map_err(db_err)?;
    let overrides: Vec<_> = overrides.iter().collect();
    let visible =
        policy::quiz_visible_to_user(pool, &quiz, &cp, me, &overrides, &students, &sections)
            .await?;
    if visibility_only {
        return Ok(visible);
    }
    let periods = quizzes::course_has_grading_periods(pool, course.id)
        .await
        .map_err(db_err)?;
    Ok(policy::eval_quiz_rights(
        pool,
        &course,
        &quiz,
        &cp,
        me,
        visible,
        periods,
        req.call.ctx.clock.now_naive(),
    )
    .await?
    .read)
}

pub(super) async fn module_item(req: &GqlRequest, id: i64) -> Result<bool, Fallback> {
    use canvas_db::modules_rows;
    use canvas_policy::coursework_facts::{self, CourseworkScope};
    let pool = req.call.ctx.app.db.default_pool();
    let tag = modules_rows::content_tags_by_ids(pool, &[id])
        .await
        .map_err(db_err)?
        .pop()
        .ok_or_else(helpers::missing_module)?;
    let mid = tag
        .context_module_id
        .ok_or_else(|| Fallback::nil_method("grants_right?"))?;
    let Some((module, facts, admin)) = super::ops_modules::readable_module(req, mid).await? else {
        return Ok(false);
    };
    let mut perm = Perm::load(&req.call, &GroupScope::default()).await?;
    perm.facts = facts;
    if !perm
        .ask(|p| {
            p.facts
                .courses
                .get(&CourseId(module.context_id))
                .is_some_and(|c| p.grants(c, req.viewer_id().map(UserId), "read"))
        })
        .await?
    {
        return Ok(false);
    }
    if admin {
        return Ok(true);
    }
    if tag.workflow_state != "active" {
        return Ok(false);
    }
    let Some(cid) = tag.content_id else {
        return Ok(true);
    };
    let kind = tag.content_type_str();
    let assignment = if kind == "WikiPage" {
        graphql_rows::page_assignment(pool, cid)
            .await
            .map_err(db_err)?
    } else {
        modules_rows::item_assignment_id(pool, kind, cid)
            .await
            .map_err(db_err)?
    };
    if let Some(aid) = assignment {
        let cw = CourseworkScope {
            assignments: vec![aid],
            ..Default::default()
        };
        coursework_facts::load(pool, &mut perm.facts, &cw)
            .await
            .map_err(db_err)?;
        return perm
            .ask(|p| {
                p.facts
                    .coursework
                    .assignments
                    .get(&aid)
                    .is_none_or(|a| p.assignment_visible_to_user(a, req.viewer_id().map(UserId)))
            })
            .await;
    }
    if matches!(kind, "Quizzes::Quiz" | "Quiz") {
        return quiz(req, cid, true).await;
    }
    Ok(true)
}

pub(super) async fn setting_access(req: &GqlRequest) -> Result<bool, Fallback> {
    let me = UserId(req.user_id);
    let viewer = req.viewer_id().map(UserId);
    let mut perm = Perm::load(
        &req.call,
        &GroupScope {
            users: vec![me],
            ..Default::default()
        },
    )
    .await?;
    perm.ask(|p| {
        p.grants(
            p.account(p.facts.site_admin),
            viewer,
            "manage_internal_settings",
        )
    })
    .await
}

pub(super) async fn tag(req: &GqlRequest, kind: &str, id: i64) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    if !graphql_rows::cast_id_exists(pool, kind, id)
        .await
        .map_err(db_err)?
    {
        return Ok(false);
    }
    if kind == "InstitutionalTagAssociation" {
        // This model does not include the Canvas permissions mixin.
        return Err(Fallback::raised(
            "NoMethodError",
            "undefined method 'grants_any_right?' for an instance of InstitutionalTagAssociation"
                .into(),
        ));
    }
    let me = UserId(req.user_id);
    let root = req.call.ctx.domain_root_account.id;
    let mut perm = Perm::load(
        &req.call,
        &GroupScope {
            users: vec![me],
            ..Default::default()
        },
    )
    .await?;
    if !perm
        .feature_enabled_account(root, "institutional_tags")
        .await?
    {
        return Ok(false);
    }
    perm.ask(|p| {
        p.grants(
            p.account(AccountId(root)),
            req.viewer_id().map(UserId),
            "manage_institutional_tags_view",
        )
    })
    .await
}

pub(super) async fn preferences(
    req: &GqlRequest,
    user: &str,
) -> Result<Option<graphql_rows::InboxPreferences>, Fallback> {
    if !crate::routes::quizzes::common::site_admin_feature_enabled(&req.call, "inbox_settings")
        .await?
    {
        return Ok(None);
    }
    let ctx = &req.call.ctx;
    // write-safety: first read creates defaults. Further reads reuse the row without updating it.
    graphql_rows::inbox_preferences(
        ctx.app.db.default_pool(),
        ctx.domain_root_account.id,
        user,
        ctx.clock.now_naive(),
    )
    .await
    .map(Some)
    .map_err(db_err)
}

/// InboxSettings is a concrete query result but does not implement Node.
/// GraphQL-Ruby lists possible types in schema traversal order, whereas
/// introspection sorts them alphabetically.
pub(super) fn unresolved_inbox(row: &graphql_rows::InboxPreferences) -> Fallback {
    const TYPES: &str = "OutcomeProficiency, OutcomeCalculationMethod, ModuleItem, Section, GradingPeriod, AssignmentGroup, Enrollment, Notification, NotificationPolicy, CommunicationChannel, MediaObject, UsageRights, Folder, File, Conversation, MessageableContext, GroupSet, Group, MessageableUser, OutcomeFriendlyDescriptionType, LearningOutcome, Submission, CommentBankItem, DiscussionEntry, Discussion, InstitutionalTagCategory, InstitutionalTag, User, ModuleProgression, Module, Quiz, Page, Rubric, GradingStandard, PostPolicy, AllocationRule, PeerReviewSubAssignment, Assignment, CustomGradeStatus, GradingPeriodGroup, Term, ContentTag, LearningOutcomeGroup, Course, StandardGradeStatus, Account, InternalSetting, AccountNotification, Progress, InstitutionalTagAssociation";
    let message = format!(
        "The value from \"node\" on \"Query\" could not be resolved to \"Node\". (Received: `nil`, Expected: [{TYPES}]) Make sure you have defined a `resolve_type` proc on your schema and that value `#<Inbox::Entities::InboxSettings:0x{identity:016x} @id={}, @user_id={:?}, @root_account_id={}",
        row.id,
        row.user_id,
        row.root_account_id,
        identity = row.id
    );
    Fallback::after_write(crate::after_write::RubyError {
        class: "GraphQL::Types::Relay::Node::UnresolvedTypeError",
        message,
    })
}
